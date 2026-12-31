import assert from 'node:assert/strict';
import {createHash, createPrivateKey, createPublicKey, sign, verify} from 'node:crypto';
import {mkdirSync, readFileSync, writeFileSync} from 'node:fs';

const [operation, file, tag] = process.argv.slice(2);
assert.match(tag, /^v(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)$/);
const version = tag.slice(1);
assert.ok(version.length <= 32);
const publicHex = readFileSync(new URL('../../publisher.pub', import.meta.url), 'utf8').trim();
assert.match(publicHex, /^[a-f0-9]{64}$/);
const pub = {kty: 'OKP', crv: 'Ed25519', x: Buffer.from(publicHex, 'hex').toString('base64url')};
const publicKey = createPublicKey({format: 'jwk', key: pub});

// 与 src/package.rs 的产品标记、32 字节版本字段和签名范围保持一致。
const field = Buffer.alloc(32);
field.write(version, 'ascii');
const marker = Buffer.from('EarLink/Windows-x64/v1', 'ascii');
const trailer = Buffer.concat([marker, field]);
const maxSize = 24 * 1024 * 1024;
const data = readFileSync(file);
assert.ok(data.length >= 2 && data.length <= maxSize && data.subarray(0, 2).equals(Buffer.from('MZ')));

function check(image) {
  assert.ok(image.length >= 2 + trailer.length + 64 && image.length <= maxSize);
  const body = image.subarray(0, -64);
  assert.ok(body.subarray(-trailer.length).equals(trailer), 'Unexpected product or version');
  assert.ok(verify(null, body, publicKey, image.subarray(-64)), 'Invalid release signature');
}

if (operation === 'verify') {
  check(data);
  console.log('Verified EarLink', tag);
} else {
  assert.equal(operation, 'sign');
  assert.equal(process.env.GITHUB_REPOSITORY, 'fanweiya/EarLink');
  assert.equal(process.env.GITHUB_EVENT_NAME, 'push');
  assert.equal(process.env.GITHUB_REF, 'refs/tags/' + tag);
  assert.equal(process.env.RUNNER_ENVIRONMENT, 'github-hosted');
  assert.ok(data.length + trailer.length + 64 <= maxSize);
  assert.ok(!data.subarray(-trailer.length - 64, -96).equals(marker), 'Already signed');
  if (!/^[0-9a-f]{64}$/.test(process.env.EARLINK_SIGNING_SEED_HEX ?? '')) {
    throw new Error('Missing or malformed EarLink signing seed');
  }
  const seed = Buffer.from(process.env.EARLINK_SIGNING_SEED_HEX, 'hex');
  delete process.env.EARLINK_SIGNING_SEED_HEX;
  const key = createPrivateKey({format: 'jwk', key: {...pub, d: seed.toString('base64url')}});
  seed.fill(0);
  assert.ok(createPublicKey(key).equals(publicKey), 'Wrong EarLink signing identity');
  const body = Buffer.concat([data, trailer]);
  const image = Buffer.concat([body, sign(null, body, key)]);
  check(image);
  mkdirSync('signed');
  writeFileSync('signed/EarLink-Setup.exe', image, {flag: 'wx'});
  const digest = createHash('sha256').update(image).digest('hex');
  writeFileSync('signed/SHA256SUMS.txt', digest + '  EarLink-Setup.exe\n', {flag: 'wx'});
}
