// Site-wide behaviour: smart OS detection for the hero CTA, and one-click copy.
import { loadManifest, platform, primaryFile } from "./release.mjs";

const LABELS = {
  windows: { name: "Windows", cta: "Download for Windows" },
  macos: { name: "macOS", cta: "Download for macOS" },
  linux: { name: "Linux", cta: "Download for Linux" },
};

// navigator.userAgentData first (Chromium), then the UA string, then
// navigator.platform for engines that freeze it. iPadOS reports a desktop UA,
// so the touch-point check keeps it on macOS rather than mislabelling Linux.
export function detectOS() {
  const uaData = navigator.userAgentData;
  if (uaData && typeof uaData.platform === "string") {
    const p = uaData.platform.toLowerCase();
    if (p.includes("windows")) return "windows";
    if (p.includes("mac")) return "macos";
    if (p.includes("linux") || p.includes("chrome os")) return "linux";
  }

  const ua = (navigator.userAgent || "").toLowerCase();
  const plat = (navigator.platform || "").toLowerCase();
  if (ua.includes("windows") || plat.includes("win")) return "windows";
  if (ua.includes("mac os") || ua.includes("macintosh") || plat.includes("mac")) return "macos";
  if (ua.includes("android")) return "linux";
  if (ua.includes("linux") || ua.includes("x11") || ua.includes("cros")) return "linux";
  if (navigator.maxTouchPoints > 1 && plat.includes("mac")) return "macos";
  return "windows";
}

function setHeroCTA() {
  const cta = document.querySelector("[data-hero-cta]");
  if (!cta) return;

  const os = detectOS();
  const label = LABELS[os] || LABELS.windows;
  cta.dataset.os = os;
  cta.href = `/downloads.html#${os}`;

  const text = cta.querySelector("[data-cta-label]");
  if (text) text.textContent = label.cta;

  const note = document.querySelector("[data-detected-os]");
  if (note) note.textContent = label.name;

  // Upgrade the CTA to a direct artefact only when a real release exists.
  loadManifest().then((manifest) => {
    const file = primaryFile(platform(manifest, os));
    if (!file || !file.url) return;
    cta.href = file.url;
    cta.setAttribute("download", "");
    const version = document.querySelector("[data-release-version]");
    if (version) version.textContent = `v${manifest.version}`;
  });
}

async function copyText(text) {
  if (navigator.clipboard && window.isSecureContext) {
    await navigator.clipboard.writeText(text);
    return;
  }
  const area = document.createElement("textarea");
  area.value = text;
  area.setAttribute("readonly", "");
  area.style.position = "fixed";
  area.style.opacity = "0";
  document.body.appendChild(area);
  area.select();
  document.execCommand("copy");
  area.remove();
}

function wireCopyButtons() {
  document.addEventListener("click", async (event) => {
    const button = event.target.closest("[data-copy]");
    if (!button) return;
    const value = button.dataset.copy;
    if (!value) return;
    const original = button.textContent;
    try {
      await copyText(value);
      button.dataset.copied = "true";
      button.textContent = "Copied";
    } catch {
      button.textContent = "Copy failed";
    }
    setTimeout(() => {
      button.dataset.copied = "false";
      button.textContent = original;
    }, 1600);
  });
}

function stampYear() {
  document.querySelectorAll("[data-year]").forEach((el) => {
    el.textContent = String(new Date().getFullYear());
  });
}

setHeroCTA();
wireCopyButtons();
stampYear();
