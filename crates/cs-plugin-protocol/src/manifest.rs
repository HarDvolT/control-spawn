//! `plugin.json`: what a plugin is, and what it may do. Everything is checked before any of its code runs.

use std::collections::BTreeSet;

use cs_model::{CapabilityKind, PluginId, device::is_reserved_on_windows, turns_text};
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Bigger than any honest manifest.
pub const MAX_MANIFEST: usize = 64 * 1024;
/// Nobody fills in more.
const MOST_FIELDS: usize = 12;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: PluginId,
    pub name: String,
    pub version: Version,
    pub publisher: String,
    /// The SDK versions it was built for, such as `^0.1`.
    pub sdk: VersionReq,
    pub platforms: Vec<String>,
    pub provides: Provides,
    #[serde(default)]
    pub permissions: Permissions,
    /// What the user types in before the plugin can work, in this order.
    #[serde(default)]
    pub setup: Vec<Field>,
    pub backend: Backend,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provides {
    pub capabilities: Vec<CapabilityKind>,
}

/// One line of the form. The answer comes with the settings, or through `secret.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub name: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    pub kind: FieldKind,
    /// The plugin works without it.
    #[serde(default)]
    pub optional: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    Text,
    /// Never shown again, and kept with the secrets. Its name has to be one of them.
    Secret,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Backend {
    /// A program inside the plugin's folder. It gets no arguments.
    pub run: String,
}

/// An unknown permission is an error, not a warning: the user would otherwise say yes to something we don't show.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Permissions {
    #[serde(rename = "network.lan")]
    pub network_lan: bool,
    #[serde(rename = "network.internet")]
    pub network_internet: bool,
    pub notifications: bool,
    /// The names of the secrets it may keep.
    pub secrets: BTreeSet<String>,
    pub hid: Vec<Hid>,
    /// A program on this PC. Windows doesn't let a boxed plugin reach one, so the core talks to it.
    #[serde(rename = "local.service", skip_serializing_if = "Option::is_none")]
    pub local_service: Option<LocalService>,
}

/// The core knows where each one is, and which messages may pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LocalService {
    OpenRgb,
}

/// One part of one USB device. The core opens it and checks every message; the plugin never does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hid {
    pub vendor: Hex4,
    pub product: Hex4,
    pub page: Hex4,
    pub protocol: HidProtocol,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HidProtocol {
    /// Logitech.
    Hidpp20,
    /// Keyboards with open firmware.
    Via,
    /// A private protocol, limited to the message shapes a reviewer approved.
    Pattern,
}

/// Four hex digits, such as `046D`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Hex4(pub u16);

impl TryFrom<String> for Hex4 {
    type Error = &'static str;
    fn try_from(text: String) -> Result<Self, &'static str> {
        const WHY: &str = "USB numbers are four hex digits, such as 046D";
        if text.len() != 4 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(WHY);
        }
        u16::from_str_radix(&text, 16).map(Self).map_err(|_| WHY)
    }
}

impl From<Hex4> for String {
    fn from(n: Hex4) -> Self {
        format!("{:04X}", n.0)
    }
}

/// Who vouches for a plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    /// Ours, signed, and shipped with the app.
    Official,
    /// Built by us from reviewed source, then signed.
    Community,
    /// A folder the user picked. Shown as "Not reviewed".
    Local,
}

#[derive(Debug, Error)]
pub enum BadManifest {
    #[error("the manifest is too big")]
    TooBig,
    #[error("the manifest can't be read: {0}")]
    Unreadable(#[from] serde_json::Error),
    #[error("the folder is called {folder}, but the plugin says it is {id}")]
    WrongFolder { folder: String, id: PluginId },
    #[error("{0} can't be empty or longer than 80 characters")]
    BadText(&'static str),
    #[error("it was made for another version of the plugin kit")]
    WrongSdk,
    #[error("it doesn't run on Windows on a normal 64-bit PC")]
    WrongPlatform,
    #[error("it doesn't say what it can do")]
    NoCapabilities,
    #[error("the program must be an .exe inside the plugin's own folder")]
    BadProgram,
    #[error("a secret's name uses small letters, digits and dashes")]
    BadSecretName,
    #[error("the form for {0} can't be shown")]
    BadField(String),
    #[error("only plugins that ship with the app may work with appliances that heat")]
    HeatNeedsOfficial,
    #[error("only plugins that ship with the app may work with plugs")]
    PlugNeedsOfficial,
    #[error("this USB protocol is only for plugins that ship with the app")]
    PatternNeedsOfficial,
    #[error("only plugins that ship with the app may talk to another program on this PC")]
    ServiceNeedsOfficial,
    #[error("a plugin may only use the part of a USB device its maker set aside for settings")]
    UsbPageRefused,
}

impl Manifest {
    /// Reads and checks a manifest. `folder` is the name of the folder it was found in, and `sdk` the version we serve.
    pub fn read(text: &str, folder: &str, sdk: &Version, trust: Trust) -> Result<Self, BadManifest> {
        if text.len() > MAX_MANIFEST {
            return Err(BadManifest::TooBig);
        }
        let manifest: Manifest = serde_json::from_str(text)?;
        manifest.check(folder, sdk, trust)?;
        Ok(manifest)
    }

    fn check(&self, folder: &str, sdk: &Version, trust: Trust) -> Result<(), BadManifest> {
        if self.id.as_str() != folder {
            return Err(BadManifest::WrongFolder { folder: folder.to_owned(), id: self.id.clone() });
        }
        for (what, text) in [("the name", &self.name), ("the publisher", &self.publisher)] {
            // These are shown right beside "Allow".
            if !shown(text, 80) {
                return Err(BadManifest::BadText(what));
            }
        }
        if !self.sdk.matches(sdk) {
            return Err(BadManifest::WrongSdk);
        }
        if !self.platforms.iter().any(|p| p == "windows-x64") {
            return Err(BadManifest::WrongPlatform);
        }
        if self.provides.capabilities.is_empty() {
            return Err(BadManifest::NoCapabilities);
        }
        if !is_program_inside_folder(&self.backend.run) {
            return Err(BadManifest::BadProgram);
        }
        let named =
            |s: &String| !s.is_empty() && s.len() <= 40 && s.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-'));
        if !self.permissions.secrets.iter().all(named) {
            return Err(BadManifest::BadSecretName);
        }
        if self.setup.len() > MOST_FIELDS {
            return Err(BadManifest::BadField("so many things".into()));
        }
        for (i, field) in self.setup.iter().enumerate() {
            let fine = named(&field.name)
                && shown(&field.label, 80)
                && field.hint.as_ref().is_none_or(|hint| shown(hint, 200))
                && !self.setup[..i].iter().any(|other| other.name == field.name)
                // Otherwise the plugin couldn't read it, or a password would lie among the settings.
                && (field.kind == FieldKind::Secret) == self.permissions.secrets.contains(&field.name);
            if !fine {
                return Err(BadManifest::BadField(field.name.chars().take(40).collect()));
            }
        }
        if trust != Trust::Official && self.provides.capabilities.contains(&CapabilityKind::Appliance) {
            return Err(BadManifest::HeatNeedsOfficial);
        }
        // There may be a heater behind a plug.
        if trust != Trust::Official && self.provides.capabilities.contains(&CapabilityKind::Switch) {
            return Err(BadManifest::PlugNeedsOfficial);
        }
        if trust != Trust::Official && self.permissions.local_service.is_some() {
            return Err(BadManifest::ServiceNeedsOfficial);
        }
        for hid in &self.permissions.hid {
            // Makers put their settings on pages 0xFF00 and up. Keyboards, mice, media keys and security keys (0xF1D0)
            // are all below that. A maker's page can still leak keys, which is why the core also checks each message.
            if hid.page.0 < 0xFF00 {
                return Err(BadManifest::UsbPageRefused);
            }
            if hid.protocol == HidProtocol::Pattern && trust != Trust::Official {
                return Err(BadManifest::PatternNeedsOfficial);
            }
        }
        Ok(())
    }
}

/// One line that reads as what it is: no control characters, and no marks that turn the text around.
fn shown(text: &str, most: usize) -> bool {
    !text.trim().is_empty() && text.chars().count() <= most && !text.chars().any(|c| c.is_control() || turns_text(c))
}

/// `backend/yeelight.exe`, and nothing cleverer. Written for Windows' rules on any system.
fn is_program_inside_folder(path: &str) -> bool {
    path.len() <= 120
        && path.to_ascii_lowercase().ends_with(".exe")
        && path.split('/').all(|part| {
            let plain = part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
            let device = is_reserved_on_windows(part.split('.').next().unwrap_or_default());
            plain && !part.is_empty() && !part.starts_with('.') && !part.ends_with('.') && !device
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const FOLDER: &str = "com.controlspawn.yeelight";

    fn yeelight() -> Value {
        json!({
            "id": FOLDER, "name": "Yeelight", "version": "0.1.0", "publisher": "Control Spawn",
            "sdk": "^0.1", "platforms": ["windows-x64"],
            "provides": { "capabilities": ["light@1"] },
            "permissions": { "network.lan": true },
            "backend": { "run": "backend/yeelight.exe" }
        })
    }
    fn read(manifest: &Value, trust: Trust) -> Result<Manifest, BadManifest> {
        Manifest::read(&manifest.to_string(), FOLDER, &Version::new(0, 1, 4), trust)
    }
    fn with(pointer: &str, value: Value) -> Value {
        let mut m = yeelight();
        let (parent, key) = pointer.rsplit_once('/').unwrap();
        m.pointer_mut(parent).unwrap().as_object_mut().unwrap().insert(key.into(), value);
        m
    }

    /// What the schema can't say.
    #[test]
    fn a_password_is_always_a_secret_and_nothing_is_asked_twice() {
        let form = |fields: Value| {
            let mut m = with("/permissions", json!({ "secrets": ["password"] }));
            m["setup"] = fields;
            read(&m, Trust::Local)
        };
        let field = |name: &str, kind: &str| json!({ "name": name, "label": "Label", "kind": kind });
        assert!(form(json!([field("address", "text"), field("password", "secret")])).is_ok());
        for bad in [
            json!([field("password", "text")]),
            json!([field("pin", "secret")]),
            json!([field("address", "text"), field("address", "text")]),
        ] {
            assert!(matches!(form(bad), Err(BadManifest::BadField(_))));
        }
    }

    #[test]
    fn reads_the_manifest_in_the_plan() {
        let manifest = read(&yeelight(), Trust::Local).unwrap();
        assert!(manifest.permissions.network_lan && !manifest.permissions.network_internet);
        assert_eq!(manifest.provides.capabilities, [CapabilityKind::Light]);
    }

    #[test]
    fn a_plugin_cannot_ask_for_fans_or_for_anything_we_do_not_show() {
        for permission in ["fan.channel", "usb.hid", "files", "network.lan "] {
            let error =
                read(&with(&format!("/permissions/{}", permission.replace('/', "")), json!(true)), Trust::Official).unwrap_err();
            assert!(matches!(error, BadManifest::Unreadable(_)), "{permission}: {error}");
        }
        assert!(read(&with("/provides/capabilities", json!(["light@1", "fan.channel"])), Trust::Official).is_err());
        assert!(read(&with("/runAsAdmin", json!(true)), Trust::Official).is_err());
    }

    #[test]
    fn the_program_stays_in_its_folder() {
        for good in ["yeelight.exe", "backend/yeelight.exe", "bin/x64/my-plugin_1.2.EXE"] {
            assert!(read(&with("/backend/run", json!(good)), Trust::Local).is_ok(), "{good}");
        }
        for bad in [
            "",
            ".exe",
            "../other/yeelight.exe",
            "backend/../../x.exe",
            r"backend\yeelight.exe",
            r"C:\Windows\System32\cmd.exe",
            "C:/x.exe",
            "//server/share/x.exe",
            "/x.exe",
            "backend//x.exe",
            "backend/x.exe:hidden.exe",
            "backend/x.exe --admin",
            "backend/run.cmd",
            "nul.exe",
            "con/x.exe",
            "backend/x.exe ",
            "dir./x.exe",
        ] {
            assert!(matches!(read(&with("/backend/run", json!(bad)), Trust::Official), Err(BadManifest::BadProgram)), "{bad}");
        }
    }

    #[test]
    fn heat_and_private_usb_protocols_are_only_for_our_own_plugins() {
        let fryer = with("/provides/capabilities", json!(["appliance@1"]));
        assert!(read(&fryer, Trust::Official).is_ok());
        for trust in [Trust::Local, Trust::Community] {
            assert!(matches!(read(&fryer, trust), Err(BadManifest::HeatNeedsOfficial)));
        }
        let plug = with("/provides/capabilities", json!(["switch@1"]));
        assert!(read(&plug, Trust::Official).is_ok());
        for trust in [Trust::Local, Trust::Community] {
            assert!(matches!(read(&plug, trust), Err(BadManifest::PlugNeedsOfficial)));
        }
        let openrgb = with("/permissions/local.service", json!("openrgb"));
        assert!(read(&openrgb, Trust::Official).is_ok());
        assert!(matches!(read(&openrgb, Trust::Community), Err(BadManifest::ServiceNeedsOfficial)));
        let hid = |page: &str, protocol: &str| {
            with("/permissions/hid", json!([{ "vendor": "046D", "product": "C54D", "page": page, "protocol": protocol }]))
        };
        assert!(read(&hid("FF00", "hidpp20"), Trust::Community).is_ok());
        assert!(read(&hid("FF00", "pattern"), Trust::Official).is_ok());
        assert!(matches!(read(&hid("FF00", "pattern"), Trust::Community), Err(BadManifest::PatternNeedsOfficial)));
    }

    #[test]
    fn no_plugin_reaches_keys_media_keys_or_security_keys() {
        for page in ["0001", "0007", "000C", "000D", "F1D0", "FEFF"] {
            let hid =
                with("/permissions/hid", json!([{ "vendor": "046D", "product": "C54D", "page": page, "protocol": "hidpp20" }]));
            assert!(matches!(read(&hid, Trust::Official), Err(BadManifest::UsbPageRefused)), "{page}");
        }
    }

    #[test]
    fn refuses_a_manifest_that_does_not_fit() {
        let version = Version::new(0, 1, 4);
        let elsewhere = Manifest::read(&yeelight().to_string(), "com.example.other", &version, Trust::Local);
        assert!(matches!(elsewhere, Err(BadManifest::WrongFolder { .. })));
        assert!(matches!(
            Manifest::read(&" ".repeat(MAX_MANIFEST + 1), FOLDER, &version, Trust::Local),
            Err(BadManifest::TooBig)
        ));
        assert!(matches!(read(&with("/sdk", json!("^0.2")), Trust::Local), Err(BadManifest::WrongSdk)));
        assert!(matches!(read(&with("/platforms", json!(["linux-x64"])), Trust::Local), Err(BadManifest::WrongPlatform)));
        assert!(matches!(read(&with("/provides/capabilities", json!([])), Trust::Local), Err(BadManifest::NoCapabilities)));
        assert!(matches!(read(&with("/name", json!("Lamp\nReviewed")), Trust::Local), Err(BadManifest::BadText("the name"))));
        assert!(matches!(read(&with("/name", json!("Lamp\u{202e}dewei")), Trust::Local), Err(BadManifest::BadText("the name"))));
        assert!(matches!(read(&with("/permissions/secrets", json!(["Token!"])), Trust::Local), Err(BadManifest::BadSecretName)));
    }
}
