// Points the download buttons at the files of the latest published release.
// The buttons already link to the Releases page in the HTML, so anything
// that goes wrong here (no release yet, API down or rate-limited, a file
// missing) leaves a working link.

export const RELEASES_URL = 'https://github.com/MatiasBarrionuevo/autodotic/releases';
const LATEST_API = 'https://api.github.com/repos/MatiasBarrionuevo/autodotic/releases/latest';

/** Download links for `release` (the API's latest-release JSON, or null). */
export function pickDownloads(release) {
  const assets = release?.assets ?? [];
  const find = (suffix) =>
    assets.find((a) => a.name.endsWith(suffix))?.browser_download_url ?? RELEASES_URL;
  return {
    version: release?.tag_name ?? null,
    mac: find('.dmg'),
    appimage: find('.AppImage'),
    deb: find('.deb'),
  };
}

async function latestRelease(fetchImpl) {
  try {
    const res = await fetchImpl(LATEST_API, { headers: { Accept: 'application/vnd.github+json' } });
    return res.ok ? await res.json() : null;
  } catch {
    return null;
  }
}

/** Fetches the latest release and updates the buttons and version label. */
export async function wireDownloads(doc, fetchImpl = fetch) {
  const d = pickDownloads(await latestRelease(fetchImpl));
  for (const [id, href] of [['dl-mac', d.mac], ['dl-appimage', d.appimage], ['dl-deb', d.deb]]) {
    const el = doc.getElementById(id);
    if (el) el.href = href;
  }
  const label = doc.getElementById('dl-version');
  if (label) {
    label.textContent = d.version ?? '';
    label.hidden = d.version === null;
  }
}
