//! Pitivi titler: title clips with text, font, border and shadow.
//! A title is data rendered by the caller; this module validates the
//! plan (text, size, duration) and never renders pixels itself.



use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// A title as authored in the Pitivi titler.
#[derive(Debug, Clone, PartialEq)]
pub struct Title {
    pub text: String,
    /// Font family name, caller-supplied.
    pub font: String,
    pub font_size_pt: u32,
    /// Text border on/off (Pitivi 2022.06: border/shadow controllable).
    pub border: bool,
    /// Drop shadow on/off.
    pub shadow: bool,
    /// Text colour as #RRGGBB.
    pub colour: String,
}

impl Title {
    pub fn new(text: &str) -> Result<Self> {
        if text.trim().is_empty() {
            return Err(DriverError::Input(("title text must not be empty").into()));
        }
        Ok(Self {
            text: text.to_string(),
            font: "Sans".to_string(),
            font_size_pt: 48,
            border: false,
            shadow: false,
            colour: "#FFFFFF".to_string(),
        })
    }

    pub fn with_font(mut self, font: &str, size_pt: u32) -> Result<Self> {
        if size_pt == 0 || size_pt > 500 {
            return Err(DriverError::Input(("font size must be in 1..=500 pt").into()));
        }
        self.font = font.to_string();
        self.font_size_pt = size_pt;
        Ok(self)
    }

    pub fn with_border(mut self, border: bool, shadow: bool) -> Self {
        self.border = border;
        self.shadow = shadow;
        self
    }

    pub fn with_colour(mut self, colour: &str) -> Result<Self> {
        let ok = colour.len() == 7
            && colour.starts_with('#')
            && colour[1..].chars().all(|c| c.is_ascii_hexdigit());
        if !ok {
            return Err(DriverError::Input(("colour must be #RRGGBB").into()));
        }
        self.colour = colour.to_string();
        Ok(self)
    }
}

/// Style preset for a title (data only).
#[derive(Debug, Clone, PartialEq)]
pub struct TitleStyle {
    pub name: String,
    pub font: String,
    pub font_size_pt: u32,
    pub border: bool,
    pub shadow: bool,
    pub colour: String,
}

impl TitleStyle {
    /// The plain default title style.
    pub fn plain() -> Self {
        Self {
            name: "plain".to_string(),
            font: "Sans".to_string(),
            font_size_pt: 48,
            border: false,
            shadow: false,
            colour: "#FFFFFF".to_string(),
        }
    }

    /// Lower-third style: smaller text with border and shadow.
    pub fn lower_third() -> Self {
        Self {
            name: "lower-third".to_string(),
            font: "Sans".to_string(),
            font_size_pt: 32,
            border: true,
            shadow: true,
            colour: "#FFFFFF".to_string(),
        }
    }

    pub fn apply_to(&self, title: &mut Title) {
        title.font = self.font.clone();
        title.font_size_pt = self.font_size_pt;
        title.border = self.border;
        title.shadow = self.shadow;
        title.colour = self.colour.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_defaults() {
        let t = Title::new("Hello").unwrap();
        assert_eq!(t.font_size_pt, 48);
        assert!(!t.border);
        assert_eq!(t.colour, "#FFFFFF");
    }

    #[test]
    fn empty_title_refused() {
        assert!(Title::new("   ").is_err());
    }

    #[test]
    fn font_size_bounds() {
        assert!(Title::new("Hi").unwrap().with_font("Sans", 0).is_err());
        assert!(Title::new("Hi").unwrap().with_font("Sans", 501).is_err());
        assert!(Title::new("Hi").unwrap().with_font("Sans", 500).is_ok());
    }

    #[test]
    fn colour_validation() {
        assert!(Title::new("Hi").unwrap().with_colour("#FF00AA").is_ok());
        assert!(Title::new("Hi").unwrap().with_colour("red").is_err());
        assert!(Title::new("Hi").unwrap().with_colour("#GGGGGG").is_err());
    }

    #[test]
    fn lower_third_style() {
        let mut t = Title::new("Name").unwrap();
        TitleStyle::lower_third().apply_to(&mut t);
        assert_eq!(t.font_size_pt, 32);
        assert!(t.border);
        assert!(t.shadow);
    }
}
