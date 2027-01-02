use crate::{audio, transport, windows};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process,
};

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub source: bool,
    pub host: String,
    pub headphones: String,
    pub mic: String,
    pub system: String,
    pub cable: String,
    pub cable_off: bool,
    pub active: bool,
    pub check_on_start: bool,
    pub route: crate::update::Route,
    pub peer_key: String,
    pub peer_name: String,
    pub identity: String,
}

#[derive(Serialize, Default)]
pub struct Devices {
    pub outputs: Vec<String>,
    pub inputs: Vec<String>,
    pub cables: Vec<String>,
    pub default_out: String,
    pub default_in: String,
}

pub fn cable_mic(name: &str) -> Option<&'static str> {
    let s = name.to_lowercase();
    if s.contains("cable input") && (s.contains("vb-audio") || s.contains("vb audio")) {
        Some("CABLE Output")
    } else {
        None
    }
}

fn handsfree(name: &str) -> bool {
    let s = name.to_lowercase();
    s.contains("hands-free") || s.contains("hands free") || s.contains("免提")
}

impl Devices {
    pub fn apply_new_devices(&self, cfg: &mut Settings) {
        if !cfg.cable_off && cfg.cable.is_empty() {
            cfg.cable = self.cables.first().cloned().unwrap_or_default();
        }
        if cfg.mic.is_empty() && self.default_is_virtual() {
            if let Some(mic) = self.inputs.iter().find(|s| handsfree(s)) {
                cfg.mic = mic.clone();
            }
        }
    }

    fn default_is_virtual(&self) -> bool {
        let name = self.default_in.to_lowercase();
        name.contains("virtual mic") || name.contains("cable output")
    }

    pub fn mic_ready(&self, mic: &str) -> bool {
        if mic.is_empty() {
            !self.default_in.is_empty() && !self.default_is_virtual()
        } else {
            self.inputs.iter().any(|s| s == mic)
        }
    }

    pub fn read() -> Result<Self> {
        let (outputs, inputs) = audio::devices()?;
        let mut cables: Vec<_> = outputs
            .iter()
            .filter(|s| cable_mic(s).is_some())
            .cloned()
            .collect();
        cables.sort_by_key(|s| !s.to_lowercase().contains("vb-audio"));
        Ok(Self {
            outputs,
            inputs,
            cables,
            default_out: audio::default_output_name().unwrap_or_default(),
            default_in: audio::default_input_name().unwrap_or_default(),
        })
    }

    pub fn recommend(&self, source: bool) -> Result<Settings> {
        let stereo = self
            .outputs
            .iter()
            .find(|s| s.to_lowercase().contains("stereo"));
        let mic = self.inputs.iter().find(|s| handsfree(s));
        Ok(Settings {
            source,
            host: String::new(),
            headphones: stereo.cloned().unwrap_or_default(),
            mic: mic.cloned().unwrap_or_default(),
            cable: self.cables.first().cloned().unwrap_or_default(),
            identity: windows::protect(&transport::generate_key()?)?,
            active: source,
            ..Settings::default()
        })
    }

    pub fn output_for_call(&self, settings: &Settings) -> String {
        let mic = if settings.mic.is_empty() {
            &self.default_in
        } else {
            &settings.mic
        };
        let device = mic.rsplit_once('(').map(|(_, id)| id).unwrap_or(mic);
        if handsfree(mic) {
            if let Some(name) = self
                .outputs
                .iter()
                .find(|s| handsfree(s) && s.ends_with(device))
            {
                return name.clone();
            }
        }
        settings.headphones.clone()
    }
}

pub fn dir() -> Result<PathBuf> {
    let path =
        PathBuf::from(env::var_os("LOCALAPPDATA").context("无法读取用户目录")?).join("EarLink");
    fs::create_dir_all(&path)?;
    Ok(path)
}

impl Settings {
    pub fn load(devices: &Devices, source: bool) -> Result<Self> {
        let path = dir()?.join("settings.json");
        if path.exists() {
            let mut cfg =
                serde_json::from_slice(&fs::read(path)?).context("无法读取 EarLink 配置")?;
            devices.apply_new_devices(&mut cfg);
            return Ok(cfg);
        }
        let settings = devices.recommend(source)?;
        settings.save()?;
        Ok(settings)
    }

    pub fn save(&self) -> Result<()> {
        self.save_to(&dir()?)
    }

    fn save_to(&self, base: &Path) -> Result<()> {
        // 临时名带 pid 与随机后缀：双实例同写时各写各的临时文件，
        // 同目录 rename 仍保证 settings.json 原子替换、不出现半截内容。
        let mut random = [0u8; 8];
        getrandom::getrandom(&mut random).context("生成临时文件名失败")?;
        let tmp = base.join(format!(
            "settings.{}.{}.tmp",
            process::id(),
            hex::encode(random)
        ));
        fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        fs::rename(tmp, base.join("settings.json")).context("保存设置失败")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_settings_keep_pairing_and_default_to_proxy() -> Result<()> {
        let mut old: Settings = serde_json::from_str(r#"{"peer_key":"saved","active":true}"#)?;
        assert_eq!(old.route, crate::update::Route::Com);
        assert!(!old.check_on_start);
        old.route = crate::update::Route::Org;
        let saved: Settings = serde_json::from_slice(&serde_json::to_vec(&old)?)?;
        assert_eq!(saved.route, crate::update::Route::Org);
        assert_eq!(saved.peer_key, "saved");
        assert!(saved.active);
        Ok(())
    }

    #[test]
    fn call_uses_matching_headset() {
        let out = "耳机 (Test Headset Hands-Free AG Audio)";
        let devices = Devices {
            outputs: vec![out.into()],
            ..Default::default()
        };
        let mut settings = Settings {
            headphones: "Stereo".into(),
            mic: "耳麦 (Test Headset Hands-Free AG Audio)".into(),
            ..Default::default()
        };
        assert_eq!(devices.output_for_call(&settings), out);
        settings.mic = "USB mic".into();
        assert_eq!(devices.output_for_call(&settings), "Stereo");
    }

    #[test]
    fn concurrent_saves_do_not_collide() -> Result<()> {
        let mut random = [0u8; 8];
        getrandom::getrandom(&mut random)?;
        let base = env::temp_dir().join(format!(
            "earlink-settings-test-{}-{}",
            process::id(),
            hex::encode(random)
        ));
        fs::create_dir_all(&base)?;
        let writers: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|host| {
                let base = base.clone();
                std::thread::spawn(move || -> Result<()> {
                    let settings = Settings {
                        host: host.into(),
                        ..Default::default()
                    };
                    for _ in 0..20 {
                        settings.save_to(&base)?;
                    }
                    Ok(())
                })
            })
            .collect();
        for writer in writers {
            writer.join().expect("writer thread panicked")?;
        }
        let saved: Settings = serde_json::from_slice(&fs::read(base.join("settings.json"))?)?;
        assert!(saved.host == "a" || saved.host == "b");
        let leftovers: Vec<_> = fs::read_dir(&base)?
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "tmp"))
            .collect();
        assert!(leftovers.is_empty(), "残留临时文件: {leftovers:?}");
        fs::remove_dir_all(&base)?;
        Ok(())
    }

    #[test]
    fn physical_speakers_are_not_mic_routes() {
        assert_eq!(cable_mic("Speakers (Realtek)"), None);
        assert_eq!(
            cable_mic("Virtual Speakers (Virtual Speakers for AudioRelay)"),
            None
        );
        assert_eq!(
            cable_mic("CABLE Input (VB-Audio Virtual Cable)"),
            Some("CABLE Output")
        );
    }
}
