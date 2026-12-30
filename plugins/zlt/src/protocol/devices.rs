//! The router's list of connected devices.

use serde_json::Value;

use super::value::{Reply, text};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectedDevice {
    /// Uppercase with colons.
    pub mac: String,
    pub ip: String,
    /// The name the device gave itself, if any.
    pub name: Option<String>,
    /// Empty when unknown.
    pub vendor: &'static str,
    /// "Wi-Fi 5 GHz (-54 dBm)", "Wi-Fi", "Cable" or empty.
    pub link: String,
}

/// `None` when the reply holds no device list at all, which is not the same as an empty list.
pub fn parse(reply: &Reply) -> Option<Vec<ConnectedDevice>> {
    let list = reply.get("dhcp_list_info")?.as_array()?;
    let wifi: Vec<(String, String)> = [("wlan24g_wifi_info", "Wi-Fi 2.4 GHz"), ("wlan5g_wifi_info", "Wi-Fi 5 GHz")]
        .into_iter()
        .flat_map(|(key, band)| wifi_links(reply, key, band))
        .collect();

    let mut devices: Vec<ConnectedDevice> = Vec::new();
    for item in list.iter().filter_map(Value::as_object) {
        // One damaged entry must not lose the others.
        let (Some(mac), ip) = (normalize_mac(&text(item, "mac")), text(item, "ip")) else { continue };
        if ip.is_empty() {
            continue;
        }
        let link = match wifi.iter().rfind(|(wifi_ip, _)| *wifi_ip == ip) {
            Some((_, link)) => link.clone(),
            None => match text(item, "interface").as_str() {
                "wlan" => "Wi-Fi".to_owned(),
                "eth" => "Cable".to_owned(),
                _ => String::new(),
            },
        };
        let name = Some(text(item, "hostname")).filter(|name| !matches!(name.as_str(), "" | "*" | "unknown"));
        if let Some(known) = devices.iter_mut().find(|device| device.mac == mac) {
            known.ip = ip;
            known.link = link;
            known.name = name.or(known.name.take());
        } else {
            devices.push(ConnectedDevice { vendor: vendor(&mac), mac, ip, name, link });
        }
    }
    Some(devices)
}

/// `(ip, link)` for each device on one Wi-Fi band.
fn wifi_links(reply: &Reply, key: &str, band: &str) -> Vec<(String, String)> {
    let Some(list) = reply.get(key).and_then(Value::as_array) else { return Vec::new() };
    list.iter()
        .filter_map(Value::as_object)
        .map(|item| (text(item, "ip"), text(item, "rssi")))
        .filter(|(ip, _)| !ip.is_empty())
        .map(|(ip, rssi)| {
            let link = if rssi.parse::<i32>().is_ok() { format!("{band} ({rssi} dBm)") } else { band.to_owned() };
            (ip, link)
        })
        .collect()
}

/// `None` unless it is 12 hex digits, with or without `:` or `-`, and not all zeros.
fn normalize_mac(mac: &str) -> Option<String> {
    let digits: String = mac.chars().filter(|c| !matches!(c, ':' | '-')).collect();
    let valid = digits.len() == 12 && digits.bytes().all(|b| b.is_ascii_hexdigit());
    if !valid || digits.bytes().all(|b| b == b'0') {
        return None;
    }
    let digits = digits.to_ascii_uppercase();
    let pairs: Vec<&str> = (0..12).step_by(2).map(|i| &digits[i..i + 2]).collect();
    Some(pairs.join(":"))
}

/// The maker, from the first half of a normalized address.
fn vendor(mac: &str) -> &'static str {
    if let Some((_, name)) = VENDORS.iter().find(|(prefix, _)| mac.starts_with(prefix)) {
        return name;
    }
    // This bit marks an address the device picked at random.
    let private = u8::from_str_radix(&mac[..2], 16).is_ok_and(|first| first & 0x02 != 0);
    if private { "Private address (usually a phone or tablet)" } else { "" }
}

/// Makers' public prefixes. These name a company, not a device.
#[rustfmt::skip]
const VENDORS: &[(&str, &str)] = &[
    ("00:1A:11", "Google"), ("3C:5A:B4", "Google"), ("F4:F5:D8", "Google"), ("D8:6C:63", "Google"),
    ("F0:D2:F1", "Amazon"), ("74:C2:46", "Amazon"), ("FC:65:DE", "Amazon"), ("44:65:0D", "Amazon"),
    ("00:1B:63", "Apple"), ("28:CF:E9", "Apple"), ("3C:07:54", "Apple"), ("A4:83:E7", "Apple"),
    ("F0:18:98", "Apple"), ("BC:92:6B", "Apple"), ("DC:A9:04", "Apple"), ("8C:85:90", "Apple"),
    ("AC:BC:32", "Apple"), ("F8:FF:C2", "Apple"),
    ("00:16:6C", "Samsung"), ("5C:0A:5B", "Samsung"), ("8C:77:12", "Samsung"), ("A0:0B:BA", "Samsung"),
    ("CC:07:AB", "Samsung"), ("F4:7B:09", "Samsung"), ("64:1C:AE", "Samsung"), ("84:25:19", "Samsung"),
    ("28:6C:07", "Xiaomi"), ("64:09:80", "Xiaomi"), ("9C:99:A0", "Xiaomi"), ("F8:A4:5F", "Xiaomi"),
    ("50:8F:4C", "Xiaomi"),
    ("00:E0:FC", "Huawei"), ("28:6E:D4", "Huawei"), ("48:46:FB", "Huawei"), ("E8:CD:2D", "Huawei"),
    ("AC:E2:15", "Huawei"),
    ("A4:3B:FA", "Oppo"), ("2C:5B:B8", "Oppo"), ("C8:F2:30", "Oppo"),
    ("00:1E:75", "LG"), ("10:68:3F", "LG"), ("A8:23:FE", "LG"), ("C4:36:6C", "LG"),
    ("00:1D:BA", "Sony"), ("FC:F1:52", "Sony"), ("AC:9B:0A", "Sony"), ("70:9E:29", "Sony"),
    ("14:CC:20", "TP-Link"), ("50:C7:BF", "TP-Link"), ("C0:4A:00", "TP-Link"), ("F4:F2:6D", "TP-Link"),
    ("98:DA:C4", "TP-Link"),
    ("00:1B:21", "Intel"), ("3C:A9:F4", "Intel"), ("8C:8D:28", "Intel"), ("A4:4C:C8", "Intel"),
    ("F8:63:3F", "Intel"),
    ("00:E0:4C", "Realtek"), ("52:54:00", "Virtual machine"), ("00:15:5D", "Hyper-V"),
    ("B8:27:EB", "Raspberry Pi"), ("DC:A6:32", "Raspberry Pi"), ("18:B4:30", "Nest"),
    ("FC:3F:FC", "Router (ZLT)"),
];

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // Addresses are made up: 192.0.2.x is reserved for examples, and the MAC endings are 00:00:0x.
    fn parse_json(value: Value) -> Option<Vec<ConnectedDevice>> {
        parse(value.as_object().unwrap())
    }

    #[test]
    fn list_is_merged_with_wifi_details() {
        let devices = parse_json(json!({
            "dhcp_list_info": [
                {"hostname": "Example-Phone", "ip": "192.0.2.10", "mac": "02:00:00:00:00:01", "interface": "wlan"},
                {"hostname": "*", "ip": "192.0.2.11", "mac": "a4-4c-c8-00-00-02", "interface": "eth"},
                {"hostname": "bad"},
            ],
            "wlan5g_wifi_info": [{"ip": "192.0.2.10", "rssi": "-54"}],
        }))
        .unwrap();
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].mac, "02:00:00:00:00:01");
        assert_eq!(devices[0].name.as_deref(), Some("Example-Phone"));
        assert_eq!(devices[0].link, "Wi-Fi 5 GHz (-54 dBm)");
        assert_eq!(devices[1].mac, "A4:4C:C8:00:00:02");
        assert_eq!((devices[1].name.as_deref(), devices[1].vendor), (None, "Intel"));
        assert_eq!(devices[1].link, "Cable");
    }

    #[test]
    fn damaged_entries_do_not_lose_the_others() {
        let devices = parse_json(json!({"dhcp_list_info": [
            {"ip": "192.0.2.10", "mac": "?"},
            {"ip": "192.0.2.11", "mac": "zz:zz:zz:zz:zz:zz"},
            {"ip": "192.0.2.12", "mac": "00:00:00:00:00:00"},
            {"ip": "192.0.2.13", "mac": "éé00000000"},
            "text", null,
            {"ip": "192.0.2.14", "mac": "02:00:00:00:00:04"},
        ]}))
        .unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!(devices[0].ip, "192.0.2.14");
    }

    #[test]
    fn missing_list_is_not_an_empty_list() {
        assert_eq!(parse_json(json!({"success": true})), None);
        assert_eq!(parse_json(json!({"dhcp_list_info": []})), Some(vec![]));
    }

    #[test]
    fn same_device_twice_is_one_device() {
        let devices = parse_json(json!({"dhcp_list_info": [
            {"hostname": "Example", "ip": "192.0.2.10", "mac": "02:00:00:00:00:01"},
            {"hostname": "", "ip": "192.0.2.20", "mac": "02-00-00-00-00-01"},
        ]}))
        .unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!((devices[0].ip.as_str(), devices[0].name.as_deref()), ("192.0.2.20", Some("Example")));
    }

    #[test]
    fn vendors_and_private_addresses() {
        assert_eq!(vendor("A4:83:E7:00:00:01"), "Apple");
        assert!(vendor("02:00:00:00:00:01").starts_with("Private address"));
        assert_eq!(vendor("00:00:01:00:00:00"), "");
        // Virtual machines use a "private" prefix, so the table has to be asked first.
        assert_eq!(vendor("52:54:00:00:00:01"), "Virtual machine");
    }
}
