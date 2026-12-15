//! Reader mode extraction: page HTML in, clean article out.

use url::Url;

use crate::error::EngineError;

/// A page reduced to its article.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderArticle {
    /// Article title.
    pub title: String,
    /// Author line, empty when the page has none.
    pub byline: String,
    /// Sanitised article HTML, no scripts, no ads.
    pub content_html: String,
    /// Plain text of the article, for search and text-to-speech.
    pub text: String,
    /// Word count.
    pub word_count: usize,
    /// Estimated reading time, rounded up, minimum one minute.
    pub reading_minutes: u32,
    /// Document language tag, empty when unknown.
    pub language: String,
    /// Base URL for relative links inside the article.
    pub base_url: Url,
}

/// Reader mode typography, applied by the reader stylesheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderTypography {
    /// Font size in pixels.
    pub font_size_px: u16,
    /// Line height multiplier, in percent.
    pub line_height_percent: u16,
    /// Maximum column width in pixels.
    pub max_width_px: u32,
    /// Body font family.
    pub font_family: String,
    /// Dark, sepia or light background.
    pub dark: bool,
    /// Sepia background.
    pub sepia: bool,
}

impl Default for ReaderTypography {
    fn default() -> Self {
        Self {
            font_size_px: 20,
            line_height_percent: 160,
            max_width_px: 720,
            font_family: "serif".to_owned(),
            dark: false,
            sepia: false,
        }
    }
}

/// Turns a rendered page into a [`ReaderArticle`].
///
/// Implemented in Phase 3 with a readability-style DOM scorer. A page with no
/// extractable body must return [`EngineError::Extraction`], never an empty
/// article.
pub trait ReaderExtractor {
    /// Extracts the article from `html`, resolving relative links against
    /// `base_url`.
    fn extract(&self, html: &str, base_url: &Url) -> Result<ReaderArticle, EngineError>;
}
