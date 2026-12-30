//! `plugin.json`. Input: who vouches for the plugin (one byte), then the file.

#![no_main]

use control_spawn_fuzz::assert_shown;
use cs_model::CapabilityKind;
use cs_plugin_protocol::manifest::{FieldKind, HidProtocol, MAX_MANIFEST, Manifest, Trust};
use libfuzzer_sys::fuzz_target;
use serde_json::Value;

fuzz_target!(|data: &[u8]| {
    let Some((who, rest)) = data.split_first() else { return };
    let Ok(text) = std::str::from_utf8(rest) else { return };
    let trust = match who % 3 {
        0 => Trust::Official,
        1 => Trust::Community,
        _ => Trust::Local,
    };
    // The type comes from `Manifest::read`, so we need no semver dependency of our own.
    let sdk = serde_json::from_value(Value::from("0.1.0")).expect("a version");
    // A plugin's folder carries its id. Without this, almost every input would stop at that check.
    let value: Option<Value> = serde_json::from_str(text).ok();
    let folder = value.as_ref().and_then(|v| v.get("id")).and_then(Value::as_str).unwrap_or("com.example.lamp");
    let Ok(manifest) = Manifest::read(text, folder, &sdk, trust) else { return };

    assert!(text.len() <= MAX_MANIFEST);
    assert_eq!(manifest.id.as_str(), folder);
    for shown in [&manifest.name, &manifest.publisher] {
        assert_shown(shown, 80);
        assert!(!shown.trim().is_empty());
    }
    assert!(!manifest.provides.capabilities.is_empty());
    assert!(manifest.platforms.iter().any(|p| p == "windows-x64"));
    let run = &manifest.backend.run;
    assert!(run.len() <= 120 && run.to_ascii_lowercase().ends_with(".exe") && !run.contains(['\\', ':', ' ']), "{run}");
    assert!(run.split('/').all(|part| !part.is_empty() && !part.starts_with('.')), "{run}");
    assert!(manifest.setup.len() <= 12);
    for (i, field) in manifest.setup.iter().enumerate() {
        assert_shown(&field.label, 80);
        assert!(!manifest.setup[..i].iter().any(|other| other.name == field.name));
        assert_eq!(field.kind == FieldKind::Secret, manifest.permissions.secrets.contains(&field.name));
    }
    assert!(manifest.permissions.hid.iter().all(|hid| hid.page.0 >= 0xFF00));
    if trust != Trust::Official {
        assert!(!manifest.provides.capabilities.contains(&CapabilityKind::Appliance));
        assert!(manifest.permissions.hid.iter().all(|hid| hid.protocol != HidProtocol::Pattern));
    }

    let written = serde_json::to_string(&manifest).expect("a manifest can be written");
    // Writing out the defaults can push a file near the limit over it.
    if written.len() <= MAX_MANIFEST {
        let again = Manifest::read(&written, folder, &sdk, trust).expect("what we write, we can read");
        assert_eq!(again, manifest);
    }
});
