import { test } from 'node:test';
import assert from 'node:assert/strict';
import { RELEASES_URL, pickDownloads, wireDownloads } from './download.js';

const asset = (name) => ({ name, browser_download_url: `https://dl.example/${name}` });
const release = (...names) => ({ tag_name: 'v0.1.0', assets: names.map(asset) });

test('picks each platform file', () => {
  const d = pickDownloads(release(
    'AuTo-DoTic_0.1.0_universal.dmg',
    'AuTo-DoTic_0.1.0_amd64.AppImage',
    'AuTo-DoTic_0.1.0_amd64.deb',
  ));
  assert.deepEqual(d, {
    version: 'v0.1.0',
    mac: 'https://dl.example/AuTo-DoTic_0.1.0_universal.dmg',
    appimage: 'https://dl.example/AuTo-DoTic_0.1.0_amd64.AppImage',
    deb: 'https://dl.example/AuTo-DoTic_0.1.0_amd64.deb',
  });
});

test('falls back when release is null', () => {
  assert.deepEqual(pickDownloads(null), {
    version: null, mac: RELEASES_URL, appimage: RELEASES_URL, deb: RELEASES_URL,
  });
});

test('missing asset falls back', () => {
  const d = pickDownloads(release('a_universal.dmg', 'a_amd64.AppImage'));
  assert.equal(d.deb, RELEASES_URL);
  assert.equal(d.mac, 'https://dl.example/a_universal.dmg');
  assert.equal(d.appimage, 'https://dl.example/a_amd64.AppImage');
});

test('ignores signature and archive files', () => {
  const d = pickDownloads(release('x.dmg.sig', 'x.AppImage.tar.gz', 'x.deb.sig'));
  assert.equal(d.mac, RELEASES_URL);
  assert.equal(d.appimage, RELEASES_URL);
  assert.equal(d.deb, RELEASES_URL);
});

function fakeDoc() {
  const els = {};
  for (const id of ['dl-mac', 'dl-appimage', 'dl-deb', 'dl-version']) {
    els[id] = { href: 'unset', textContent: '', hidden: false };
  }
  return { els, getElementById: (id) => els[id] ?? null };
}

test('wireDownloads falls back on fetch error', async () => {
  for (const fetchImpl of [
    async () => { throw new Error('offline'); },
    async () => ({ ok: false, status: 404, json: async () => ({}) }),
  ]) {
    const doc = fakeDoc();
    await wireDownloads(doc, fetchImpl);
    assert.equal(doc.els['dl-mac'].href, RELEASES_URL);
    assert.equal(doc.els['dl-appimage'].href, RELEASES_URL);
    assert.equal(doc.els['dl-deb'].href, RELEASES_URL);
    assert.equal(doc.els['dl-version'].hidden, true);
  }
});

test('wireDownloads sets direct links and version', async () => {
  const doc = fakeDoc();
  const body = release('a_universal.dmg', 'a_amd64.AppImage', 'a_amd64.deb');
  await wireDownloads(doc, async () => ({ ok: true, status: 200, json: async () => body }));
  assert.equal(doc.els['dl-mac'].href, 'https://dl.example/a_universal.dmg');
  assert.equal(doc.els['dl-deb'].href, 'https://dl.example/a_amd64.deb');
  assert.equal(doc.els['dl-version'].textContent, 'v0.1.0');
  assert.equal(doc.els['dl-version'].hidden, false);
});
