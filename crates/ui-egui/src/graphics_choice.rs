// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which graphics processor draws the window, on a computer that has both an integrated and a
//! dedicated one: File › Options › General › Graphics. The integrated one is plenty for mail and
//! uses less power, so it is the default. The desktop app applies the choice before the window is
//! made, so a change counts from the next start; it offers the choice (through
//! [`crate::Services::graphics`]) only where there are both.

/// The owner's choice, kept in `ui.json` by its code; anything else read there is the default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Graphics {
    /// The processor's own graphics, where there are any (the default).
    #[default]
    Integrated,
    /// The graphics card, where there is one.
    Dedicated,
}

impl Graphics {
    /// In picker order.
    pub const ALL: [Graphics; 2] = [Graphics::Integrated, Graphics::Dedicated];

    /// The value `ui.graphics` takes and gives.
    pub fn code(self) -> &'static str {
        match self {
            Graphics::Integrated => "integrated",
            Graphics::Dedicated => "dedicated",
        }
    }

    pub fn from_code(code: &str) -> Option<Graphics> {
        Graphics::ALL.into_iter().find(|g| g.code() == code.trim())
    }

    /// Its name in Options (English; the caller translates it).
    pub fn label(self) -> &'static str {
        match self {
            Graphics::Integrated => "Integrated (uses less power)",
            Graphics::Dedicated => "Dedicated",
        }
    }
}

impl<'de> serde::Deserialize<'de> for Graphics {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = <serde_json::Value as serde::Deserialize>::deserialize(d)?;
        Ok(v.as_str().and_then(Graphics::from_code).unwrap_or_default())
    }
}

impl serde::Serialize for Graphics {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.code())
    }
}
