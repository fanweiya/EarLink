use std::collections::VecDeque;
use std::sync::mpsc::{Receiver, Sender, SyncSender};

use anyhow::{bail, ensure, Context, Result};
use cpal::{
    traits::{DeviceTrait, HostTrait, StreamTrait},
    Device, FromSample, Sample, SampleFormat, SizedSample, Stream, StreamConfig,
};

pub type Frame = Vec<i16>;
pub const FRAME_LEN: usize = 960; // 10 ms of interleaved stereo PCM.
const RATE: u32 = 48_000;
type Stereo = [f32; 2];

pub fn default_output_name() -> Option<String> {
    cpal::default_host().default_output_device()?.name().ok()
}

pub fn default_input_name() -> Option<String> {
    cpal::default_host().default_input_device()?.name().ok()
}

pub fn devices() -> Result<(Vec<String>, Vec<String>)> {
    let (mut outputs, mut inputs) = (Vec::new(), Vec::new());
    for device in cpal::default_host().devices().context("无法列出音频设备")? {
        let Ok(name) = device.name() else { continue };
        if device.default_output_config().is_ok() {
            outputs.push(name);
        } else if device.default_input_config().is_ok() {
            inputs.push(name);
        }
    }
    Ok((outputs, inputs))
}

fn device(name: &str, output: bool) -> Result<Device> {
    let host = cpal::default_host();
    if name.is_empty() {
        return if output {
            host.default_output_device()
                .context("没有可用的默认播放设备")
        } else {
            host.default_input_device().context("没有可用的默认麦克风")
        };
    }
    // Never silently substitute another microphone if the selected one disappears.
    host.devices()
        .context("无法列出音频设备")?
        .find(|d| {
            d.name().ok().as_deref() == Some(name)
                && if output {
                    d.default_output_config().is_ok()
                } else {
                    d.default_input_config().is_ok()
                }
        })
        .with_context(|| format!("设备不可用，请重新连接或选择设备「{name}」"))
}

enum Mode {
    Capture {
        loopback: bool,
        tx: SyncSender<Frame>,
    },
    Playback(Receiver<Frame>),
}

pub fn capture(
    name: &str,
    loopback: bool,
    tx: SyncSender<Frame>,
    errors: Sender<String>,
) -> Result<Stream> {
    start(name, Mode::Capture { loopback, tx }, errors)
}

pub fn playback(name: &str, rx: Receiver<Frame>, errors: Sender<String>) -> Result<Stream> {
    start(name, Mode::Playback(rx), errors)
}

fn start(name: &str, mode: Mode, errors: Sender<String>) -> Result<Stream> {
    // WASAPI enables loopback when opening an input stream on a render endpoint.
    let output = !matches!(
        mode,
        Mode::Capture {
            loopback: false,
            ..
        }
    );
    let dev = device(name, output)?;
    let supported = if output {
        dev.default_output_config()
            .context("读取播放设备格式失败")?
    } else {
        dev.default_input_config().context("读取麦克风格式失败")?
    };
    let cfg = supported.config();
    ensure!(
        cfg.channels > 0 && cfg.sample_rate.0 > 0,
        "音频设备格式无效"
    );
    let stream = match supported.sample_format() {
        SampleFormat::F32 => build::<f32>(dev, cfg, mode, errors),
        SampleFormat::I16 => build::<i16>(dev, cfg, mode, errors),
        SampleFormat::I32 => build::<i32>(dev, cfg, mode, errors),
        SampleFormat::I64 => build::<i64>(dev, cfg, mode, errors),
        SampleFormat::U8 => build::<u8>(dev, cfg, mode, errors),
        format => bail!("不支持的音频格式 {format}"),
    }
    .context("无法打开音频设备，请检查设备连接与麦克风权限")?;
    stream.play().context("音频设备启动失败")?;
    Ok(stream)
}

fn build<T>(
    dev: Device,
    cfg: StreamConfig,
    mode: Mode,
    errors: Sender<String>,
) -> Result<Stream, cpal::BuildStreamError>
where
    T: SizedSample + FromSample<f32>,
    f32: FromSample<T>,
{
    let rate = cfg.sample_rate.0;
    let channels = cfg.channels as usize;
    let on_error = move |e| {
        let _ = errors.send(format!("音频设备中断，{e}"));
    };
    match mode {
        Mode::Capture { tx, .. } => {
            let mut resampler = Resampler::new(rate, RATE);
            let mut packet = Frame::with_capacity(FRAME_LEN);
            dev.build_input_stream(
                &cfg,
                move |data: &[T], _| {
                    for input in data.chunks_exact(channels) {
                        resampler.push(stereo(input), |sample| {
                            packet.extend(sample.map(i16::from_sample));
                            if packet.len() == FRAME_LEN {
                                let full =
                                    std::mem::replace(&mut packet, Frame::with_capacity(FRAME_LEN));
                                let _ = tx.try_send(full);
                            }
                        });
                    }
                },
                on_error,
                None,
            )
        }
        Mode::Playback(rx) => {
            let mut player = Player::new(rate);
            dev.build_output_stream(
                &cfg,
                move |data: &mut [T], _| {
                    player.fill(&rx, channels, data);
                },
                on_error,
                None,
            )
        }
    }
}

fn stereo<T: Sample>(input: &[T]) -> Stereo
where
    f32: FromSample<T>,
{
    let left = input[0].to_sample::<f32>();
    let right = input.get(1).map_or(left, |s| s.to_sample::<f32>());
    // Include the center dialogue channel on surround devices.
    let center = input.get(2).map_or(0.0, |s| {
        s.to_sample::<f32>() * std::f32::consts::FRAC_1_SQRT_2
    });
    [
        (left + center).clamp(-1.0, 1.0),
        (right + center).clamp(-1.0, 1.0),
    ]
}

// Integer phase preserves the exact rate ratio across arbitrary callback sizes.
struct Resampler {
    src: u32,
    dst: u32,
    phase: u32,
    prev: Option<Stereo>,
    sum: Stereo,
}

impl Resampler {
    fn new(src: u32, dst: u32) -> Self {
        Self {
            src,
            dst,
            phase: 0,
            prev: None,
            sum: [0.0; 2],
        }
    }

    fn push(&mut self, sample: Stereo, mut emit: impl FnMut(Stereo)) {
        if self.src == self.dst {
            emit(sample);
            return;
        }
        // Average the source interval before decimation to reduce aliasing.
        if self.src > self.dst {
            let weight = self.dst.min(self.src - self.phase) as f32;
            self.sum = std::array::from_fn(|i| self.sum[i] + sample[i] * weight);
            self.phase += self.dst;
            if self.phase >= self.src {
                self.phase -= self.src;
                emit(self.sum.map(|s| s / self.src as f32));
                self.sum = sample.map(|s| s * self.phase as f32);
            }
            return;
        }
        let prev = self.prev.replace(sample).unwrap_or(sample);
        self.phase += self.dst;
        while self.phase >= self.src {
            self.phase -= self.src;
            let t = self.phase as f32 / self.dst as f32;
            emit(std::array::from_fn(|i| {
                sample[i] + t * (prev[i] - sample[i])
            }));
        }
    }
}

struct Player {
    resampler: Resampler,
    queue: VecDeque<Stereo>,
    packet_size: usize,
}

impl Player {
    fn new(rate: u32) -> Self {
        let packet_size = (rate as usize).div_ceil(100);
        Self {
            resampler: Resampler::new(RATE, rate),
            queue: VecDeque::with_capacity(12 * packet_size),
            packet_size,
        }
    }

    fn fill<T: Sample + FromSample<f32>>(
        &mut self,
        rx: &Receiver<Frame>,
        channels: usize,
        data: &mut [T],
    ) {
        let empty = self.queue.is_empty();
        for packet in rx.try_iter().take(6) {
            if packet.len() != FRAME_LEN {
                continue;
            }
            for pair in packet.chunks_exact(2) {
                self.resampler
                    .push(stereo(pair), |s| self.queue.push_back(s));
            }
        }
        // WASAPI may ask for several packets at once. Never trim data needed now.
        let target = (data.len() / channels).max(self.packet_size * 3);
        if self.queue.len() > target + self.packet_size * 2 {
            self.queue.drain(..self.queue.len() - target);
        }
        data.fill(T::EQUILIBRIUM);
        if empty && self.queue.len() < self.packet_size * 2 {
            return;
        }
        for out in data.chunks_exact_mut(channels) {
            let Some([l, r]) = self.queue.pop_front() else {
                break;
            };
            if channels == 1 {
                out[0] = T::from_sample((l + r) * 0.5);
            } else {
                out[0] = T::from_sample(l);
                out[1] = T::from_sample(r);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::sync_channel;

    #[test]
    #[ignore = "Requires a real Windows playback endpoint"]
    fn wasapi_loopback() -> Result<()> {
        let name = default_output_name().context("没有默认播放设备")?;
        let (outputs, _) = devices()?;
        assert!(outputs.contains(&name));
        let (errors, failures) = std::sync::mpsc::channel();
        let (tx, frames) = sync_channel(1);
        let (_silence, input) = sync_channel(1);
        let _capture = capture(&name, true, tx, errors.clone())?;
        // Rendering silence activates loopback on an otherwise idle endpoint.
        let _playback = playback("", input, errors)?;
        let frame = frames.recv_timeout(std::time::Duration::from_secs(3));
        if let Ok(message) = failures.try_recv() {
            bail!(message);
        }
        assert_eq!(frame?.len(), FRAME_LEN);
        Ok(())
    }

    #[test]
    #[ignore = "Requires the two AudioRelay virtual endpoints"]
    fn virtual_path() -> Result<()> {
        const SPEAKERS: &str = "Virtual Speakers (Virtual Speakers for AudioRelay)";
        const MIC: &str = "Virtual Mic (Virtual Mic for AudioRelay)";
        let (errors, failures) = std::sync::mpsc::channel();
        let (tx, frames) = sync_channel(6);
        let (feed, rx) = sync_channel(4);
        let _capture = capture(MIC, false, tx, errors.clone())?;
        let _playback = playback(SPEAKERS, rx, errors)?;

        // A -36 dBFS probe with exactly 17 periods per packet. Check phase-independent
        // power at its frequency, keeping only aggregate counts across packets.
        let step = std::f64::consts::TAU * 1700.0 / RATE as f64;
        let probe: Frame = (0..FRAME_LEN / 2)
            .flat_map(|i| [(512.0 * (i as f64 * step).sin()) as i16; 2])
            .collect();
        let (mut received, mut active, mut matches) = (0, 0, 0);
        for _ in 0..150 {
            let _ = feed.try_send(probe.clone());
            std::thread::sleep(std::time::Duration::from_millis(8));
            if let Ok(message) = failures.try_recv() {
                bail!(message);
            }
            for frame in frames.try_iter() {
                received += 1;
                let (mut sin, mut cos, mut power) = (0., 0., 0.);
                for (i, &sample) in frame.iter().step_by(2).enumerate() {
                    let x = f64::from(sample);
                    let (s, c) = (i as f64 * step).sin_cos();
                    sin += x * s;
                    cos += x * c;
                    power += x * x;
                }
                let n = (FRAME_LEN / 2) as f64;
                if power > n {
                    active += 1;
                    if 2. * (sin * sin + cos * cos) > 0.7 * n * power {
                        matches += 1;
                    }
                }
                if matches >= 5 {
                    return Ok(());
                }
            }
        }
        bail!("未确认虚拟音频通路，接收 {received} 帧，有声 {active} 帧，匹配 {matches} 帧")
    }

    #[test]
    fn downsampling_averages_the_source_interval() {
        let mut converter = Resampler::new(96_000, RATE);
        let mut output = Vec::new();
        for sample in [1., -1., 0., 1.] {
            converter.push([sample; 2], |s| output.push(s));
        }
        assert_eq!(output, [[0.; 2], [0.5; 2]]);
    }

    #[test]
    fn resampling_preserves_duration_and_channels() {
        for rate in [8_000, 16_000, 44_100, 48_000, 96_000] {
            for (from, to) in [(rate, RATE), (RATE, rate)] {
                let mut converter = Resampler::new(from, to);
                let mut count = 0;
                for _ in 0..from {
                    converter.push([-0.5, 0.75], |s| {
                        assert_eq!(s, [-0.5, 0.75]);
                        count += 1;
                    });
                }
                assert_eq!(count, to);
            }
        }
        assert_eq!(stereo(&[0.25f32]), [0.25; 2]);
    }

    #[test]
    fn single_packet_plays_on_mono_then_returns_to_silence() {
        let (tx, rx) = sync_channel(1);
        tx.send([8192, 0].repeat(FRAME_LEN / 2)).unwrap();
        let mut player = Player::new(16_000);
        let mut audio = [0i16; 160];
        player.fill(&rx, 1, &mut audio);
        assert_eq!(audio, [0; 160]);
        player.fill(&rx, 1, &mut audio);
        assert_eq!(audio, [4096; 160]);
        player.fill(&rx, 1, &mut audio);
        assert_eq!(audio, [0; 160]);
    }

    #[test]
    fn continuous_playback_handles_different_callback_sizes() {
        for packets in [1, 2, 4, 6] {
            let (tx, rx) = sync_channel(6);
            let mut player = Player::new(RATE);
            let mut audio = vec![0i16; FRAME_LEN * packets];
            for callback in 0..10 {
                for _ in 0..packets {
                    tx.send(vec![123; FRAME_LEN]).unwrap();
                }
                player.fill(&rx, 2, &mut audio);
                if callback > 0 {
                    assert!(audio.iter().all(|&x| x == 123));
                }
            }
        }
    }

    #[test]
    fn backlog_keeps_recent_packets() {
        let (tx, rx) = sync_channel(6);
        for value in 1..=6 {
            tx.send(vec![value; FRAME_LEN]).unwrap();
        }
        let mut player = Player::new(RATE);
        let mut audio = [0i16; FRAME_LEN];
        player.fill(&rx, 2, &mut audio);
        assert_eq!(audio, [4; FRAME_LEN]);
        assert_eq!(player.queue.len(), FRAME_LEN);
    }
}
