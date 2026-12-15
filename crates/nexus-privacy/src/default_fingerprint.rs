//! Default fingerprint policy: deterministic per container, no server involved.
//!
//! The goal is not to be invisible. It is to stop the cheap, reliable
//! fingerprints: canvas readback, audio readback, GPU strings, core count and
//! timezone. Every value derives from [`fingerprint_seed`], so one container
//! keeps one identity across restarts and two containers never share one.

use crate::fingerprint::{FingerprintPolicy, FingerprintProfile, fingerprint_seed};
use nexus_core::{ContainerId, ProfileId};

/// Vendors reported to `WEBGL_debug_renderer_info`.
const VENDORS: [(&str, &str); 4] = [
    ("Intel Inc.", "Intel Iris OpenGL Engine"),
    (
        "Google Inc. (Intel)",
        "ANGLE (Intel, Intel(R) UHD Graphics 620 Direct3D11)",
    ),
    ("Apple Inc.", "Apple M1"),
    (
        "Google Inc. (AMD)",
        "ANGLE (AMD, AMD Radeon RX 580 Direct3D11)",
    ),
];

/// Core counts reported to scripts.
const CORE_COUNTS: [u8; 5] = [2, 4, 6, 8, 12];

/// Timezones reported to scripts.
const TIMEZONES: [&str; 6] = [
    "UTC",
    "Europe/Berlin",
    "Europe/London",
    "America/New_York",
    "Asia/Singapore",
    "Australia/Sydney",
];

/// Deterministic policy used until a user picks their own settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DefaultFingerprintPolicy;

impl DefaultFingerprintPolicy {
    /// Builds the profile for a container without going through the trait.
    #[must_use]
    pub fn profile(&self, profile: ProfileId, container: ContainerId) -> FingerprintProfile {
        let seed = fingerprint_seed(profile, container);
        let (vendor, renderer) = VENDORS[(seed % VENDORS.len() as u64) as usize];
        FingerprintProfile {
            canvas_noise: true,
            audio_noise: true,
            webgl_vendor: vendor.to_owned(),
            webgl_renderer: renderer.to_owned(),
            timezone: Some(TIMEZONES[((seed >> 8) % TIMEZONES.len() as u64) as usize].to_owned()),
            hardware_concurrency: Some(
                CORE_COUNTS[((seed >> 16) % CORE_COUNTS.len() as u64) as usize],
            ),
            seed,
        }
    }
}

impl FingerprintPolicy for DefaultFingerprintPolicy {
    fn profile_for(&self, profile: ProfileId, container: ContainerId) -> FingerprintProfile {
        self.profile(profile, container)
    }

    fn script(&self, profile: &FingerprintProfile) -> String {
        let seed = profile.seed;
        let mut script = String::from("(() => {\n  'use strict';\n");
        script.push_str(&format!("  const seed = {seed}n;\n"));
        if profile.canvas_noise {
            script.push_str(CANVAS_JS);
        }
        if profile.audio_noise {
            script.push_str(AUDIO_JS);
        }
        script.push_str(&format!(
            "  Object.defineProperty(navigator, 'webglVendorSpoof', {{ value: true, configurable: false }});\n  const spoofGetParameter = (proto) => {{\n    if (!proto) return;\n    const original = proto.getParameter;\n    proto.getParameter = function (parameter) {{\n      if (parameter === 37445) return {};\n      if (parameter === 37446) return {};\n      return original.call(this, parameter);\n    }};\n  }};\n  if (typeof WebGLRenderingContext !== 'undefined') spoofGetParameter(WebGLRenderingContext.prototype);\n  if (typeof WebGL2RenderingContext !== 'undefined') spoofGetParameter(WebGL2RenderingContext.prototype);\n",
            js_string(&profile.webgl_vendor),
            js_string(&profile.webgl_renderer)
        ));
        if let Some(cores) = profile.hardware_concurrency {
            script.push_str(&format!(
                "  Object.defineProperty(navigator, 'hardwareConcurrency', {{ get: () => {cores} }});\n"
            ));
        }
        if let Some(timezone) = &profile.timezone {
            script.push_str(&format!(
                "  const spoofedZone = {};\n  const dateTimeFormat = Intl.DateTimeFormat;\n  Intl.DateTimeFormat = function (...args) {{\n    const instance = new dateTimeFormat(...args);\n    const original = instance.resolvedOptions.bind(instance);\n    instance.resolvedOptions = () => Object.assign(original(), {{ timeZone: spoofedZone }});\n    return instance;\n  }};\n  Intl.DateTimeFormat.prototype = dateTimeFormat.prototype;\n",
                js_string(timezone)
            ));
        }
        script.push_str("})();\n");
        script
    }
}

/// Adds deterministic noise to canvas readback. The noise comes from a small
/// integer hash of the pixel index and the container seed, so the same canvas
/// read twice returns the same bytes while a fingerprint hash differs per
/// container.
const CANVAS_JS: &str = r"  const noisy = (data) => {
    for (let index = 0; index < data.length; index += 4) {
      const mixed = (seed ^ BigInt(index)) * 6364136223846793005n;
      const delta = Number((mixed >> 33n) & 1n);
      data[index] = (data[index] + delta) & 0xff;
    }
    return data;
  };
  const originalGetImageData = CanvasRenderingContext2D.prototype.getImageData;
  CanvasRenderingContext2D.prototype.getImageData = function (...args) {
    const image = originalGetImageData.apply(this, args);
    noisy(image.data);
    return image;
  };
  const originalToDataURL = HTMLCanvasElement.prototype.toDataURL;
  HTMLCanvasElement.prototype.toDataURL = function (...args) {
    const context = this.getContext('2d');
    if (context) {
      try {
        const image = originalGetImageData.call(context, 0, 0, this.width, this.height);
        noisy(image.data);
        context.putImageData(image, 0, 0);
      } catch (error) {
        /* tainted canvas: nothing to read anyway */
      }
    }
    return originalToDataURL.apply(this, args);
  };
";

/// Adds deterministic noise to `AudioBuffer` readback.
const AUDIO_JS: &str = r"  if (typeof AudioBuffer !== 'undefined') {
    const originalChannelData = AudioBuffer.prototype.getChannelData;
    AudioBuffer.prototype.getChannelData = function (...args) {
      const data = originalChannelData.apply(this, args);
      for (let index = 0; index < data.length; index += 512) {
        const mixed = (seed ^ BigInt(index)) * 2862933555777941757n;
        data[index] += Number((mixed >> 40n) & 0xffn) / 1e7;
      }
      return data;
    };
  }
";

/// Quotes a string for JavaScript.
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

    fn profile() -> FingerprintProfile {
        DefaultFingerprintPolicy.profile(ProfileId::new(1), ContainerId::new(2))
    }

    #[test]
    fn a_container_keeps_one_identity() {
        let policy = DefaultFingerprintPolicy;
        assert_eq!(
            policy.profile(ProfileId::new(1), ContainerId::new(2)),
            profile()
        );
    }

    #[test]
    fn containers_get_different_identities() {
        let policy = DefaultFingerprintPolicy;
        let first = policy.profile(ProfileId::new(1), ContainerId::new(2));
        let second = policy.profile(ProfileId::new(1), ContainerId::new(3));
        assert_ne!(first.seed, second.seed);
        assert!(
            first.webgl_renderer != second.webgl_renderer
                || first.timezone != second.timezone
                || first.hardware_concurrency != second.hardware_concurrency
        );
    }

    #[test]
    fn the_script_carries_every_patched_surface() {
        let script = DefaultFingerprintPolicy.script(&profile());
        for needle in [
            "getImageData",
            "toDataURL",
            "getChannelData",
            "37445",
            "37446",
            "hardwareConcurrency",
            "Intl.DateTimeFormat",
        ] {
            assert!(script.contains(needle), "missing {needle}");
        }
        assert!(script.starts_with("(() => {"));
        assert!(script.trim_end().ends_with("})();"));
    }

    #[test]
    fn strings_are_quoted_for_javascript() {
        assert_eq!(js_string(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(js_string("</script>"), "\"\\u003c/script\\u003e\"");
    }

    #[test]
    fn the_script_is_deterministic() {
        let policy = DefaultFingerprintPolicy;
        assert_eq!(
            policy.script(&profile()),
            policy
                .script(&DefaultFingerprintPolicy.profile(ProfileId::new(1), ContainerId::new(2)))
        );
    }
}
