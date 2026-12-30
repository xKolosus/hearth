//! How large a page is shown and as which device, and the orders that tell the browser so.

use super::protocol::{ErrorCode, Fail};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const MIN_SIDE: u32 = 240;
pub const MAX_SIDE: u32 = 2560;

/// What a tab was asked to look like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    #[default]
    Desktop,
    Mobile,
    Custom {
        width: u32,
        height: u32,
    },
}

impl Preset {
    /// Refuses a size no page is shown in. [`Viewport::from`] would bring it within bounds, which is not what was asked.
    pub fn check(self) -> Result<Preset, Fail> {
        match self {
            Preset::Custom { width, height } if [width, height].iter().any(|s| !(MIN_SIDE..=MAX_SIDE).contains(s)) => {
                Err(Fail::new(ErrorCode::BadRequest, format!("Width and height go from {MIN_SIDE} to {MAX_SIDE}.")))
            }
            fits => Ok(fits),
        }
    }
}

/// A [`Preset`] in numbers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    pub width: u32,
    pub height: u32,
    /// Never 0, which would tell the browser to use the screen's own.
    pub scale: f64,
    pub touch: bool,
    pub mobile: bool,
}

impl From<Preset> for Viewport {
    fn from(preset: Preset) -> Viewport {
        let computer = |width, height| Viewport { width, height, scale: 1.0, touch: false, mobile: false };
        match preset {
            Preset::Desktop => computer(1280, 800),
            Preset::Mobile => Viewport { width: 390, height: 844, scale: 2.0, touch: true, mobile: true },
            Preset::Custom { width, height } => computer(width.clamp(MIN_SIDE, MAX_SIDE), height.clamp(MIN_SIDE, MAX_SIDE)),
        }
    }
}

impl Viewport {
    /// For `Emulation.setDeviceMetricsOverride`.
    pub fn metrics(&self) -> Value {
        json!({
            "width": self.width, "height": self.height, "deviceScaleFactor": self.scale, "mobile": self.mobile,
            "screenWidth": self.width, "screenHeight": self.height,
        })
    }

    /// For `Emulation.setTouchEmulationEnabled`.
    pub fn touch(&self) -> Value {
        if self.touch {
            json!({ "enabled": true, "maxTouchPoints": 5 })
        } else {
            json!({ "enabled": false })
        }
    }

    /// For `Emulation.setEmitTouchEventsForMouse`: the person's mouse in the window then taps too.
    pub fn touch_for_mouse(&self) -> Value {
        json!({ "enabled": self.touch, "configuration": if self.mobile { "mobile" } else { "desktop" } })
    }

    /// For `Emulation.setUserAgentOverride`. `version` is what `Browser.getVersion` answered: the page is told the version
    /// that really draws it.
    pub fn user_agent(&self, version: &Value) -> Result<Value, Fail> {
        let own = version["userAgent"].as_str().unwrap_or_default();
        let product = version["product"].as_str().unwrap_or_default();
        let full = [product, own]
            .into_iter()
            .find_map(|text| number_after(text, "Chrome/"))
            .or_else(|| product.split_once('/').and_then(|(_, v)| number_after(v, "")))
            .ok_or_else(|| Fail::new(ErrorCode::Engine, "The browser did not say which version it is."))?;
        let major = full.split('.').next().unwrap_or(full);
        let platform = match own {
            _ if self.mobile => "Android",
            o if o.contains("Mac OS X") => "macOS",
            o if o.contains("Linux") => "Linux",
            _ => "Windows",
        };
        // The form Chrome on Android sends: the same system and "K" for every phone, and no more than the main version.
        let agent = if self.mobile || own.is_empty() {
            let (system, kind) = if self.mobile { ("Linux; Android 10; K", " Mobile") } else { ("Windows NT 10.0; Win64; x64", "") };
            format!("Mozilla/5.0 ({system}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{major}.0.0.0{kind} Safari/537.36")
        } else {
            own.to_string()
        };
        Ok(json!({
            "userAgent": agent,
            "userAgentMetadata": {
                "brands": [{ "brand": "Chromium", "version": major }],
                "fullVersionList": [{ "brand": "Chromium", "version": full }],
                "platform": platform, "platformVersion": "", "architecture": "", "model": "", "mobile": self.mobile,
            },
        }))
    }

    /// All of them, in the order to give them.
    pub fn orders(&self, version: &Value) -> Result<[(&'static str, Value); 4], Fail> {
        Ok([
            ("Emulation.setDeviceMetricsOverride", self.metrics()),
            ("Emulation.setTouchEmulationEnabled", self.touch()),
            ("Emulation.setEmitTouchEventsForMouse", self.touch_for_mouse()),
            ("Emulation.setUserAgentOverride", self.user_agent(version)?),
        ])
    }
}

/// The version (digits and dots) that follows `name` in `text`.
fn number_after<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let from = text.find(name)? + name.len();
    let rest = &text[from..];
    let number = &rest[..rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len())];
    number.starts_with(|c: char| c.is_ascii_digit()).then_some(number)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version() -> Value {
        json!({
            "product": "Edg/987.6.5.4",
            "userAgent": "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/987.0.0.0 Safari/537.36 Edg/987.0.0.0",
        })
    }

    #[test]
    fn a_preset_is_these_numbers() {
        assert_eq!(Viewport::from(Preset::Desktop), Viewport { width: 1280, height: 800, scale: 1.0, touch: false, mobile: false });
        assert_eq!(Viewport::from(Preset::Mobile), Viewport { width: 390, height: 844, scale: 2.0, touch: true, mobile: true });
        assert_eq!(Viewport::from(Preset::Custom { width: 600, height: 700 }), Viewport { width: 600, height: 700, scale: 1.0, touch: false, mobile: false });
    }

    #[test]
    fn a_size_out_of_bounds_is_refused_and_never_reaches_the_browser() {
        for (width, height) in [(239, 800), (800, 2561), (0, 0), (u32::MAX, 300)] {
            let preset = Preset::Custom { width, height };
            assert_eq!(preset.check().unwrap_err().code, ErrorCode::BadRequest);
            let v = Viewport::from(preset);
            assert!((MIN_SIDE..=MAX_SIDE).contains(&v.width) && (MIN_SIDE..=MAX_SIDE).contains(&v.height), "{v:?}");
        }
        for (width, height) in [(240, 2560), (2560, 240)] {
            assert!(Preset::Custom { width, height }.check().is_ok());
        }
    }

    #[test]
    fn the_browser_is_told_the_size_and_never_a_scale_of_zero() {
        assert_eq!(
            Viewport::from(Preset::Mobile).metrics(),
            json!({ "width": 390, "height": 844, "deviceScaleFactor": 2.0, "mobile": true, "screenWidth": 390, "screenHeight": 844 })
        );
        for preset in [Preset::Desktop, Preset::Mobile, Preset::Custom { width: 0, height: 0 }] {
            assert!(Viewport::from(preset).metrics()["deviceScaleFactor"].as_f64().unwrap() >= 1.0);
        }
    }

    #[test]
    fn only_a_phone_is_touched() {
        let (phone, desk) = (Viewport::from(Preset::Mobile), Viewport::from(Preset::Desktop));
        assert_eq!(phone.touch(), json!({ "enabled": true, "maxTouchPoints": 5 }));
        assert_eq!(phone.touch_for_mouse(), json!({ "enabled": true, "configuration": "mobile" }));
        assert_eq!(desk.touch(), json!({ "enabled": false }));
        assert_eq!(desk.touch_for_mouse(), json!({ "enabled": false, "configuration": "desktop" }));
    }

    #[test]
    fn the_page_is_told_the_version_that_draws_it() {
        let phone = Viewport::from(Preset::Mobile).user_agent(&version()).unwrap();
        let agent = phone["userAgent"].as_str().unwrap();
        assert!(agent.contains("Android") && agent.contains("Chrome/987.0.0.0 Mobile"), "{agent}");
        assert_eq!(phone["userAgentMetadata"]["mobile"], true);
        assert_eq!(phone["userAgentMetadata"]["brands"][0]["version"], "987");
        let desk = Viewport::from(Preset::Desktop).user_agent(&version()).unwrap();
        assert_eq!(desk["userAgent"], version()["userAgent"], "a computer keeps its own");
        assert_eq!(desk["userAgentMetadata"]["platform"], "Windows");
        assert_eq!(Viewport::from(Preset::Mobile).user_agent(&json!({})).unwrap_err().code, ErrorCode::Engine);
    }

    #[test]
    fn the_wire_names_a_preset_in_one_word() {
        assert_eq!(serde_json::to_string(&Preset::Mobile).unwrap(), "\"mobile\"");
        assert_eq!(serde_json::from_str::<Preset>(r#"{"custom":{"width":500,"height":600}}"#).unwrap(), Preset::Custom { width: 500, height: 600 });
    }
}
