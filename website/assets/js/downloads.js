// Downloads page: render every artefact from /releases/latest.json.
import { loadManifest, formatBytes, formatDate } from "./release.mjs";

const ICONS = {
  windows:
    '<svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M3 5.5 10.5 4.4v7.1H3V5.5Zm0 13 7.5 1.1v-7H3v5.9Zm8.7 1.3L21 21V12.6h-9.3v7.2ZM11.7 4.2 21 3v8.4h-9.3V4.2Z"/></svg>',
  macos:
    '<svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M16.2 12.7c0-2.2 1.8-3.3 1.9-3.4-1-1.5-2.6-1.7-3.2-1.7-1.4-.1-2.6.8-3.3.8-.7 0-1.7-.8-2.9-.8-1.5 0-2.9.9-3.7 2.2-1.6 2.7-.4 6.7 1.1 8.9.8 1.1 1.7 2.3 2.9 2.2 1.1 0 1.6-.7 3-.7s1.8.7 3 .7c1.3 0 2.1-1.1 2.8-2.2.9-1.3 1.3-2.5 1.3-2.6-.1 0-2.6-1-2.9-3.4ZM14.1 6c.6-.8 1.1-1.9 1-3-.9.1-2 .6-2.7 1.4-.6.7-1.1 1.8-1 2.9 1 .1 2.1-.5 2.7-1.3Z"/></svg>',
  linux:
    '<svg viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><path d="M12 2c-2 0-3.2 1.6-3.2 3.7 0 1 .1 1.7-.5 2.7-.8 1.3-2 2.6-2.5 4.3-.4 1.2-.2 2.4.4 3.1-.4.6-.6 1.3-.5 2 .1 1.2 1 2.2 2.6 2.2.8 0 1.4-.2 2.1-.3.5-.1 1.1-.2 1.6-.2s1.1.1 1.6.2c.7.1 1.3.3 2.1.3 1.6 0 2.5-1 2.6-2.2.1-.7-.1-1.4-.5-2 .6-.7.8-1.9.4-3.1-.5-1.7-1.7-3-2.5-4.3-.6-1-.5-1.7-.5-2.7C15.2 3.6 14 2 12 2Zm-1.6 3.3c.4 0 .7.4.7 1s-.3 1-.7 1-.7-.4-.7-1 .3-1 .7-1Zm3.2 0c.4 0 .7.4.7 1s-.3 1-.7 1-.7-.4-.7-1 .3-1 .7-1ZM12 7.4c.7 0 1.6.7 1.6 1.1 0 .4-.7.9-1.6.9s-1.6-.5-1.6-.9c0-.4.9-1.1 1.6-1.1Zm-2.4 8.4c.5 0 .9.1.9.3s-.6.7-1.5.7c-.8 0-1.4-.2-1.4-.5 0-.2.6-.5 1.5-.5Zm4.8 0c.9 0 1.5.3 1.5.5 0 .3-.6.5-1.4.5-.9 0-1.5-.4-1.5-.7 0-.2.4-.3.9-.3Z"/></svg>',
};

const PLATFORM_ORDER = ["windows", "macos", "linux"];

function el(tag, attrs = {}, children = []) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(attrs)) {
    if (key === "text") node.textContent = value;
    else if (key === "html") node.innerHTML = value;
    else if (key === "class") node.className = value;
    else node.setAttribute(key, value);
  }
  for (const child of children) {
    node.append(typeof child === "string" ? document.createTextNode(child) : child);
  }
  return node;
}

function fileRow(file) {
  const name = el("span", { class: "file-name", text: file.name || "unnamed artefact" });
  const meta = el("span", {
    class: "file-meta",
    text: formatBytes(file.size),
  });
  const head = el("div", { class: "file-head" }, [name, meta]);

  const download = el("a", {
    class: file.primary ? "btn btn-accent btn-sm" : "btn btn-outline btn-sm",
    href: file.url || "#",
    download: "",
  }, ["Download"]);
  if (file.primary) {
    download.setAttribute("aria-label", "Download the recommended build");
  }

  const parts = [head, download];

  if (file.sha256 && /^[a-f0-9]{64}$/i.test(file.sha256)) {
    parts.push(
      el("div", { class: "checksum" }, [
        el("code", { text: file.sha256, title: file.sha256 }),
        el("button", {
          class: "copy-btn",
          type: "button",
          "data-copy": file.sha256,
          "aria-label": `Copy SHA-256 checksum for ${file.name || "artefact"}`,
        }, ["Copy SHA-256"]),
      ]),
    );
  }

  return el("div", { class: "file" }, parts);
}

function platformCard(plat) {
  const id = plat.id;
  const card = el("section", {
    class: "card dl-card",
    id,
    "aria-labelledby": `${id}-title`,
  });

  const head = el("div", { class: "dl-head" }, [
    el("span", { html: ICONS[id] || ICONS.linux, "aria-hidden": "true" }),
    el("h2", { id: `${id}-title`, text: plat.label || id }),
  ]);
  card.append(head);

  if (plat.requirement) {
    card.append(el("p", { class: "dl-req", text: plat.requirement }));
  }

  const files = Array.isArray(plat.files) ? plat.files : [];
  if (files.length === 0) {
    card.append(el("p", { class: "dl-req", text: "No artefact in this release." }));
  } else {
    const order = (file) => (file.primary ? 0 : 1);
    [...files].sort((a, b) => order(a) - order(b)).forEach((file) => {
      card.append(fileRow(file));
    });
  }

  return card;
}

function setStatus(manifest) {
  const status = document.querySelector("[data-release-status]");
  if (!status || !manifest) return;

  const files = (manifest.platforms || []).reduce(
    (sum, p) => sum + (Array.isArray(p.files) ? p.files.length : 0),
    0,
  );
  status.replaceChildren(
    el("span", { class: "ver", text: `v${manifest.version}` }),
    el("span", { text: manifest.channel ? `${manifest.channel} channel` : "release" }),
    el("span", { text: `${files} artefact${files === 1 ? "" : "s"}` }),
    el("span", { text: manifest.released_at ? `released ${formatDate(manifest.released_at)}` : "" }),
  );
}

function emptyState() {
  const root = document.querySelector("[data-release-root]");
  if (!root) return;

  const notice = el("div", { class: "notice", role: "status" }, [
    el("strong", { text: "No published build is on this server yet. " }),
    document.createTextNode(
      "The download manifest /releases/latest.json was not found, so there is nothing to verify. ",
    ),
    el("a", { href: "https://github.com/ihsanBDA/nexusrust/releases" }, ["Watch the GitHub releases"]),
    document.createTextNode(" for the first tagged build, or "),
    el("a", { href: "https://github.com/ihsanBDA/nexusrust" }, ["build from source"]),
    document.createTextNode("."),
  ]);

  root.replaceChildren(notice);
  const status = document.querySelector("[data-release-status]");
  if (status) status.replaceChildren(el("span", { class: "ver", text: "no release" }));
}

async function render() {
  const root = document.querySelector("[data-release-root]");
  if (!root) return;

  const manifest = await loadManifest();
  if (!manifest) {
    emptyState();
    return;
  }

  setStatus(manifest);

  const byId = new Map((manifest.platforms || []).map((p) => [p.id, p]));
  const order = [
    ...PLATFORM_ORDER.filter((id) => byId.has(id)),
    ...[...byId.keys()].filter((id) => !PLATFORM_ORDER.includes(id)),
  ];

  const cards = order.map((id) => platformCard(byId.get(id)));
  root.replaceChildren(...cards);

  if (manifest.notes_url) {
    const status = document.querySelector("[data-release-status]");
    if (status) {
      status.append(el("a", { href: manifest.notes_url }, ["Release notes"]));
    }
  }
}

render();
