//! Which cells the router uses, which others it can hear, and the best one seen so far.

use super::signal::{Link, band_4g, band_5g};
use super::value::{Reply, first_text, parse_number, text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Radio {
    Lte,
    Nr,
}

impl Radio {
    pub fn name(self) -> &'static str {
        match self {
            Self::Lte => "4G",
            Self::Nr => "5G",
        }
    }
}

/// A cell the router is connected to.
#[derive(Debug, Clone, PartialEq)]
pub struct Cell {
    pub radio: Radio,
    pub band: String,
    /// One id, or several like "10+20", one for each carrier.
    pub pci: String,
    /// Channel number, or several joined with "+".
    pub channel: String,
    /// Mast and cell number. 4G only.
    pub tower: Option<(u32, u8)>,
    pub link: Link,
}

impl Cell {
    fn uses_pci(&self, pci: &str) -> bool {
        self.pci.split('+').any(|own| own.trim() == pci)
    }
}

/// A cell the router can hear but may not be using.
#[derive(Debug, Clone, PartialEq)]
pub struct Neighbor {
    pub radio: Radio,
    pub channel: String,
    pub pci: String,
    pub link: Link,
    pub is_serving: bool,
    pub stronger: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    pub lte: Cell,
    /// `None` when 5G isn't connected.
    pub nr: Option<Cell>,
    pub neighbors: Vec<Neighbor>,
    /// The operator's country and network code.
    pub plmn: String,
}

pub fn scan(data: &Reply) -> Scan {
    let lte = Cell {
        radio: Radio::Lte,
        band: band_4g(data),
        pci: text(data, "PCI"),
        channel: text(data, "FREQ"),
        tower: decode_cell_id(&text(data, "CELL_ID")),
        link: Link::lte(data),
    };
    let nr = Cell {
        radio: Radio::Nr,
        band: band_5g(data),
        pci: text(data, "PCI_5G"),
        channel: text(data, "FREQ_5G"),
        tower: None,
        link: Link::nr(data),
    };
    let nr = nr.link.present().then_some(nr);

    let mut neighbors = parse_neighbors(&text(data, "lte_info"), Radio::Lte);
    neighbors.extend(parse_neighbors(&text(data, "nr_info"), Radio::Nr));
    for neighbor in &mut neighbors {
        let serving = match neighbor.radio {
            Radio::Lte => Some(&lte),
            Radio::Nr => nr.as_ref(),
        };
        if let Some(serving) = serving {
            neighbor.is_serving = serving.uses_pci(&neighbor.pci);
            neighbor.stronger = !neighbor.is_serving
                && (above(neighbor.link.sinr, serving.link.sinr) || above(neighbor.link.rsrp, serving.link.rsrp));
        }
    }
    Scan { lte, nr, neighbors, plmn: find_plmn(data) }
}

/// True when both readings exist and the first is higher.
fn above(a: Option<f64>, b: Option<f64>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a > b)
}

/// A 4G cell id is a 28-bit number in hex: 20 bits for the mast, 8 bits for the cell on it.
fn decode_cell_id(id: &str) -> Option<(u32, u8)> {
    let id = id.trim().to_ascii_lowercase();
    let digits = id.strip_prefix("0x").unwrap_or(&id);
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let id = u32::from_str_radix(digits, 16).ok().filter(|id| *id < 1 << 28)?;
    Some((id >> 8, (id & 0xff) as u8))
}

fn find_plmn(data: &Reply) -> String {
    if let Some(plmn) = first_text(data, &["plmn", "PLMN", "network_plmn", "plmn_id", "PLMN_ID"]) {
        return plmn;
    }
    match (first_text(data, &["mcc", "MCC"]), first_text(data, &["mnc", "MNC"])) {
        (Some(mcc), Some(mnc)) => mcc + &mnc,
        _ => String::new(),
    }
}

/// Reads "channel,pci,rsrp,rsrq,sinr;..." and skips entries without a cell id.
fn parse_neighbors(list: &str, radio: Radio) -> Vec<Neighbor> {
    list.split(';')
        .filter_map(|entry| {
            let mut parts = entry.split(',').map(str::trim);
            let channel = parts.next()?.to_owned();
            let pci = parts.next().filter(|pci| !pci.is_empty())?.to_owned();
            let mut reading = || parts.next().and_then(parse_number);
            let link = Link { rsrp: reading(), rsrq: reading(), sinr: reading() };
            Some(Neighbor { radio, channel, pci, link, is_serving: false, stronger: false })
        })
        .collect()
}

/// A reading worth remembering, with the time the caller gave for it.
#[derive(Debug, Clone, PartialEq)]
pub struct Best<T> {
    pub value: T,
    pub at: f64,
}

/// Remembers the best readings, for a "Find a better spot" screen.
#[derive(Debug, Default)]
pub struct BestTracker {
    pub sinr: Option<Best<(Radio, Link)>>,
    pub rsrp: Option<Best<(Radio, Link)>>,
    pub neighbor: Option<Best<Neighbor>>,
}

impl BestTracker {
    pub fn update(&mut self, scan: &Scan, at: f64) {
        let active = scan.nr.as_ref().unwrap_or(&scan.lte);
        let keep_better = |best: &mut Option<Best<(Radio, Link)>>, read: fn(&Link) -> Option<f64>| {
            let old = best.as_ref().and_then(|best| read(&best.value.1));
            if read(&active.link) > old {
                *best = Some(Best { value: (active.radio, active.link), at });
            }
        };
        keep_better(&mut self.sinr, |link| link.sinr);
        keep_better(&mut self.rsrp, |link| link.rsrp);

        // Noise decides, strength breaks a tie. A missing reading (`None`) ranks lowest.
        let rank = |neighbor: &Neighbor| (neighbor.link.sinr, neighbor.link.rsrp);
        for neighbor in scan.neighbors.iter().filter(|n| n.link.present()) {
            if self.neighbor.as_ref().is_none_or(|best| rank(neighbor) > rank(&best.value)) {
                self.neighbor = Some(Best { value: neighbor.clone(), at });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Made up. 001-01 is the network code reserved for tests.
    fn example() -> Reply {
        json!({
            "PCI": "10+10", "currentband": "1+3", "CELL_ID": "0ABCD12",
            "RSRP": "-93", "RSRQ": "-13.0", "SINR": "1.0",
            "RSRP_5G": "-95", "RSRQ_5G": "-12", "SINR_5G": "6", "PCI_5G": "20", "currentband_5g": "78",
            "lte_info": "1500,10,-93,-13,1;1500,30,-88,-11,5;200,40,-102,-18,-4;", "nr_info": "",
            "plmn": "00101",
        })
        .as_object()
        .unwrap()
        .clone()
    }

    fn with(items: &[(&str, &str)]) -> Reply {
        let mut data = example();
        for (key, value) in items {
            data.insert((*key).into(), json!(value));
        }
        data
    }

    #[test]
    fn cell_id_splits_into_mast_and_cell() {
        assert_eq!(decode_cell_id("0ABCD12"), Some((0xABCD, 0x12)));
        assert_eq!(decode_cell_id("0xABCD12"), Some((0xABCD, 0x12)));
        for bad in ["", "zz", "-1", "+1", "0x", "10000000", "FFFFFFFFFFFFFFFF"] {
            assert_eq!(decode_cell_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn neighbors_are_parsed_and_bad_ones_skipped() {
        let found = parse_neighbors("1500,30,-88,-11,5;;bad;200,40,,,;", Radio::Lte);
        assert_eq!(found.iter().map(|n| n.pci.as_str()).collect::<Vec<_>>(), ["30", "40"]);
        assert_eq!(found[0].link.sinr, Some(5.0));
        assert_eq!(found[1].link, Link::default());
        assert!(parse_neighbors("", Radio::Nr).is_empty());
    }

    #[test]
    fn neighbors_are_marked_serving_or_stronger() {
        let scan = scan(&example());
        let marks: Vec<_> = scan.neighbors.iter().map(|n| (n.pci.as_str(), n.is_serving, n.stronger)).collect();
        assert_eq!(marks, [("10", true, false), ("30", false, true), ("40", false, false)]);
        assert_eq!(scan.lte.tower, Some((0xABCD, 0x12)));
        assert_eq!(scan.lte.band, "B1+B3");
        assert_eq!(scan.nr.unwrap().band, "n78");
        assert_eq!(scan.plmn, "00101");
    }

    #[test]
    fn no_5g() {
        assert!(scan(&with(&[("RSRP_5G", ""), ("SINR_5G", ""), ("RSRQ_5G", "")])).nr.is_none());
    }

    #[test]
    fn network_code_under_other_names() {
        assert_eq!(scan(&with(&[("plmn", ""), ("PLMN", "00102")])).plmn, "00102");
        // An empty "mcc" must not hide a filled "MCC".
        assert_eq!(scan(&with(&[("plmn", ""), ("mcc", ""), ("MCC", "001"), ("mnc", "03")])).plmn, "00103");
        assert_eq!(scan(&with(&[("plmn", ""), ("mcc", "001")])).plmn, "");
    }

    /// The X17M's own shape: a channel for each carrier and no neighbour lists.
    #[test]
    fn reply_without_neighbor_lists() {
        let mut data = with(&[("FREQ", "150+1500"), ("FREQ_5G", "630000")]);
        data.remove("lte_info");
        data.remove("nr_info");
        let scan = scan(&data);
        assert!(scan.neighbors.is_empty());
        assert_eq!(scan.lte.channel, "150+1500");
        assert_eq!(scan.nr.unwrap().channel, "630000");
    }

    #[test]
    fn best_readings_are_remembered() {
        let mut best = BestTracker::default();
        best.update(&scan(&example()), 100.0);
        best.update(&scan(&with(&[("SINR_5G", "15"), ("lte_info", "1500,30,-84,-9,9;")])), 200.0);
        best.update(&scan(&example()), 300.0);

        let sinr = best.sinr.unwrap();
        assert_eq!((sinr.value.1.sinr, sinr.at), (Some(15.0), 200.0));
        let rsrp = best.rsrp.unwrap();
        assert_eq!((rsrp.value.1.rsrp, rsrp.at), (Some(-95.0), 100.0)); // never beaten, so the first stays
        let neighbor = best.neighbor.unwrap();
        assert_eq!((neighbor.value.pci.as_str(), neighbor.at), ("30", 200.0));
    }
}
