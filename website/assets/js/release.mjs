// Shared release helpers: manifest fetch, size/date formatting, file lookup.
// The manifest is written by scripts/release/generate-manifest.sh and served
// from /releases/latest.json by nginx (see deploy/nginx-nexusrust.conf).

export const MANIFEST_URL = "/releases/latest.json";

export async function loadManifest() {
  try {
    const res = await fetch(MANIFEST_URL, { cache: "no-store" });
    if (!res.ok) return null;
    const data = await res.json();
    return data && data.version ? data : null;
  } catch {
    return null;
  }
}

export function platform(manifest, id) {
  if (!manifest || !Array.isArray(manifest.platforms)) return null;
  return manifest.platforms.find((p) => p.id === id) || null;
}

export function primaryFile(plat) {
  if (!plat || !Array.isArray(plat.files) || plat.files.length === 0) return null;
  return plat.files.find((f) => f.primary) || plat.files[0];
}

export function formatBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes <= 0) return "—";
  const units = ["B", "KB", "MB", "GB"];
  let value = bytes;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return `${value >= 10 || unit === 0 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

export function formatDate(iso) {
  if (!iso) return "";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "";
  return d.toLocaleDateString(undefined, {
    year: "numeric",
    month: "short",
    day: "numeric",
  });
}
