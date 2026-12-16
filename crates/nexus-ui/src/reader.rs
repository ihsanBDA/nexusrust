//! Reader mode and picture-in-picture, injected into the page.
//!
//! Extraction runs in the page, not in Rust: the DOM is already there, the
//! script can measure text density, and nothing has to be serialised across the
//! engine boundary. The Rust side owns the typography and the pure decisions, so
//! those are testable.

use crate::layout::Rect;

/// Wrapper id for the reader view, so toggling is idempotent.
pub const READER_ROOT_ID: &str = "nexus-reader";

/// Stylesheet for the reader view.
#[must_use]
pub fn reader_css(dark: bool, sepia: bool, columns_px: u32) -> String {
    let (background, foreground, link) = if sepia {
        ("#f4ecd8", "#3b3226", "#8a5a2b")
    } else if dark {
        ("#14171a", "#e6e6e6", "#8ab4f8")
    } else {
        ("#ffffff", "#1a1a1a", "#1a4fb4")
    };
    format!(
        r#"html, body {{ background: {background}; color: {foreground}; }}
body {{ margin: 0; font: 20px/1.6 Georgia, 'Iowan Old Style', serif; }}
#nexus-reader {{ max-width: {columns_px}px; margin: 48px auto; padding: 0 24px; }}
#nexus-reader h1 {{ font-size: 34px; line-height: 1.25; margin: 0 0 8px; }}
#nexus-reader .byline {{ opacity: .7; margin-bottom: 28px; font-size: 15px; }}
#nexus-reader p {{ margin: 0 0 22px; }}
#nexus-reader img, #nexus-reader figure {{ max-width: 100%; height: auto; }}
#nexus-reader a {{ color: {link}; }}
#nexus-reader pre, #nexus-reader code {{ font-family: ui-monospace, monospace; font-size: 15px; }}
#nexus-reader blockquote {{ margin: 24px 0; padding-left: 18px; border-left: 3px solid {link}; }}
"#
    )
}

/// Script that builds the reader view from the page's densest text container.
///
/// Running it twice restores the original page: the script keeps the previous
/// body in memory and puts it back.
#[must_use]
pub fn reader_script(css: &str) -> String {
    let css = js_string(css);
    format!(
        r#"(() => {{
  const root = document.getElementById('{READER_ROOT_ID}');
  if (root) {{
    if (window.__nexusReaderBackup) {{
      document.body.replaceWith(window.__nexusReaderBackup);
      delete window.__nexusReaderBackup;
    }}
    return;
  }}
  const score = (node) => {{
    if (!node || node.nodeType !== 1) return 0;
    const text = node.innerText || '';
    const paragraphs = node.querySelectorAll('p').length;
    return text.length + paragraphs * 120;
  }};
  const candidates = Array.from(document.querySelectorAll('article, main, [role=main], section, div'));
  let best = null;
  let bestScore = 0;
  for (const node of candidates) {{
    const value = score(node);
    if (value > bestScore) {{
      bestScore = value;
      best = node;
    }}
  }}
  if (!best || bestScore < 400) return;
  const clone = best.cloneNode(true);
  for (const junk of clone.querySelectorAll('script, style, nav, aside, form, iframe, footer, header, button')) {{
    junk.remove();
  }}
  const title = document.querySelector('h1')?.innerText || document.title;
  const byline = document.querySelector('[rel=author], .byline, .author')?.innerText || '';
  // The chosen container usually already holds the heading and byline; drop the
  // copies so the reader does not print them twice.
  for (const heading of clone.querySelectorAll('h1')) {{
    if (heading.innerText.trim() === title.trim()) heading.remove();
  }}
  if (byline) {{
    for (const line of clone.querySelectorAll('[rel=author], .byline, .author')) {{
      if (line.innerText.trim() === byline.trim()) line.remove();
    }}
  }}
  const wrapper = document.createElement('div');
  wrapper.id = '{READER_ROOT_ID}';
  const heading = document.createElement('h1');
  heading.textContent = title;
  wrapper.appendChild(heading);
  if (byline) {{
    const line = document.createElement('p');
    line.className = 'byline';
    line.textContent = byline;
    wrapper.appendChild(line);
  }}
  wrapper.appendChild(clone);
  const style = document.createElement('style');
  style.textContent = {css};
  document.head.appendChild(style);
  window.__nexusReaderBackup = document.body;
  const replacement = document.createElement('body');
  replacement.appendChild(wrapper);
  document.body.replaceWith(replacement);
  window.scrollTo(0, 0);
}})();"#
    )
}

/// Script that puts the largest video into the platform picture-in-picture
/// window. WebKit and Chromium expose different calls; both are tried.
#[must_use]
pub fn pip_script() -> String {
    r#"(() => {
  const videos = Array.from(document.querySelectorAll('video'))
    .filter((video) => video.readyState > 0);
  if (videos.length === 0) return 'no-video';
  const video = videos.sort((a, b) => (b.clientWidth * b.clientHeight) - (a.clientWidth * a.clientHeight))[0];
  if (document.pictureInPictureElement === video) {
    document.exitPictureInPicture();
    return 'closed';
  }
  if (typeof video.requestPictureInPicture === 'function') {
    video.requestPictureInPicture();
    return 'opened';
  }
  if (typeof video.webkitSetPresentationMode === 'function') {
    video.webkitSetPresentationMode('picture-in-picture');
    return 'opened';
  }
  return 'unsupported';
})();"#
        .to_owned()
}

/// Script that hides images, video and fonts for lite mode.
#[must_use]
pub fn lite_mode_css() -> String {
    "img, picture, video, source, canvas, iframe, object, embed { display: none !important; }\n\
     *{ background-image: none !important; }\n"
        .to_owned()
}

/// Init script that injects the lite-mode stylesheet into every document.
///
/// It runs before the page parses, so media is hidden before first paint and
/// stays hidden across reloads and navigations.
#[must_use]
pub fn lite_mode_script(css: &str) -> String {
    // At document start there may be no element to append to yet (WebView2);
    // fall back to DOMContentLoaded so the style is never silently lost.
    format!(
        r#"(() => {{
  const place = () => {{
    const style = document.createElement('style');
    style.id = 'nexus-lite-mode';
    style.textContent = {};
    const parent = document.head || document.documentElement;
    if (parent) parent.appendChild(style);
  }};
  if (document.head || document.documentElement) place();
  else document.addEventListener('DOMContentLoaded', place, {{ once: true }});
}})();"#,
        js_string(css)
    )
}

/// Script that reports playable media elements to the host.
///
/// Runs on page load and then observes the DOM, so a video added later by a
/// script is reported too. Messages look like `media:video|video/mp4|https://…`.
#[must_use]
pub fn media_scan_script() -> String {
    r#"(() => {
  if (!window.ipc || !window.ipc.postMessage) return;
  const report = () => {
    const post = (el, kind) => {
      const src = el.currentSrc || el.src || '';
      if (!src) return;
      window.ipc.postMessage('media:' + kind + '|' + (el.type || '') + '|' + src);
    };
    document.querySelectorAll('video').forEach((el) => post(el, 'video'));
    document.querySelectorAll('audio').forEach((el) => post(el, 'audio'));
  };
  if (!window.__nexusMedia) {
    window.__nexusMedia = true;
    const root = document.documentElement || document;
    try {
      new MutationObserver(report).observe(root, { childList: true, subtree: true });
    } catch (error) {
      /* observe is best effort; the initial report still runs */
    }
    document.addEventListener('loadedmetadata', report, true);
  }
  report();
})();"#
        .to_owned()
}

/// Minimum playing rate accepted by [`clamp_rate`].
pub const MIN_RATE: f32 = 0.25;
/// Maximum playing rate accepted by [`clamp_rate`].
pub const MAX_RATE: f32 = 4.0;

/// Clamps a requested picture-in-picture rate into the accepted range.
#[must_use]
pub fn clamp_rate(rate: f32) -> f32 {
    if !rate.is_finite() {
        return 1.0;
    }
    rate.clamp(MIN_RATE, MAX_RATE)
}

/// Places a picture-in-picture window without letting it leave the screen.
#[must_use]
pub fn place_pip(desired: Rect, screen: Rect) -> Rect {
    let width = desired.width.min(screen.width).max(0.0);
    let height = desired.height.min(screen.height).max(0.0);
    let x = desired
        .x
        .clamp(screen.x, (screen.x + screen.width - width).max(screen.x));
    let y = desired
        .y
        .clamp(screen.y, (screen.y + screen.height - height).max(screen.y));
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Quotes a string for embedding in JavaScript.
fn js_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('"');
    for character in value.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '<' => escaped.push_str("\\u003c"),
            '>' => escaped.push_str("\\u003e"),
            other => escaped.push(other),
        }
    }
    escaped.push('"');
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_script_is_idempotent_and_escapes_its_css() {
        let script = reader_script(&reader_css(true, false, 720));
        assert!(script.contains(READER_ROOT_ID));
        assert!(script.contains("__nexusReaderBackup"));
        assert!(script.contains("#14171a"));
        assert!(!script.contains("</style>"));
        assert!(script.contains("querySelectorAll('script, style"));
        assert!(script.contains("heading.remove()"));
    }

    #[test]
    fn sepia_and_dark_are_different() {
        assert!(reader_css(true, false, 700).contains("#14171a"));
        assert!(reader_css(false, true, 700).contains("#f4ecd8"));
        assert!(reader_css(false, false, 700).contains("#ffffff"));
    }

    #[test]
    fn the_media_scan_reports_video_and_audio() {
        let script = media_scan_script();
        assert!(script.contains("media:' + kind"));
        assert!(script.contains("querySelectorAll('video')"));
        assert!(script.contains("MutationObserver"));
    }

    #[test]
    fn pip_tries_both_platform_calls() {
        let script = pip_script();
        assert!(script.contains("requestPictureInPicture"));
        assert!(script.contains("webkitSetPresentationMode"));
        assert!(script.contains("'no-video'"));
    }

    #[test]
    fn lite_mode_hides_media() {
        let css = lite_mode_css();
        assert!(css.contains("video"));
        assert!(css.contains("display: none"));
        let script = lite_mode_script(&css);
        assert!(script.contains("nexus-lite-mode"));
        assert!(script.contains("document.head"));
        assert!(script.contains("DOMContentLoaded"));
    }

    #[test]
    fn rates_are_clamped_and_nan_is_neutral() {
        assert_eq!(clamp_rate(0.1), MIN_RATE);
        assert_eq!(clamp_rate(9.0), MAX_RATE);
        assert_eq!(clamp_rate(1.5), 1.5);
        assert_eq!(clamp_rate(f32::NAN), 1.0);
    }

    #[test]
    fn a_pip_window_stays_on_screen() {
        let screen = Rect {
            x: 0.0,
            y: 0.0,
            width: 1280.0,
            height: 800.0,
        };
        let placed = place_pip(
            Rect {
                x: 1200.0,
                y: 700.0,
                width: 400.0,
                height: 225.0,
            },
            screen,
        );
        assert_eq!(placed.width, 400.0);
        assert!(placed.x + placed.width <= screen.width);
        assert!(placed.y + placed.height <= screen.height);

        let oversized = place_pip(
            Rect {
                x: -50.0,
                y: -50.0,
                width: 2000.0,
                height: 1200.0,
            },
            screen,
        );
        assert_eq!(oversized.width, screen.width);
        assert_eq!(oversized.height, screen.height);
        assert_eq!(oversized.x, 0.0);
    }
}
