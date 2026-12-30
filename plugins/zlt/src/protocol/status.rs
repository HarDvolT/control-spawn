//! Everything the app shows from one signal reply.

use super::cells::{self, Scan};
use super::signal::{self, Summary};
use super::value::{Reply, first_number, first_text, number};

#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub summary: Summary,
    pub scan: Scan,
    pub details: Details,
}

/// Extra fields. `None` when the router doesn't send them. Nothing is guessed or worked out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Details {
    pub model: Option<String>,
    pub uptime_seconds: Option<f64>,
    pub monthly_bytes: Option<f64>,
    pub tower_distance_km: Option<f64>,
    pub carrier_aggregation: Option<String>,
    pub cell_id_4g: Option<String>,
    pub cell_id_5g: Option<String>,
    pub bandwidth_4g: Option<String>,
    pub bandwidth_5g: Option<String>,
    pub rssi_4g: Option<f64>,
    pub rssi_5g: Option<f64>,
}

pub fn from_signal(data: &Reply) -> Status {
    Status {
        summary: signal::summarize(data),
        scan: cells::scan(data),
        details: Details {
            model: first_text(data, &["model", "device_model"]),
            uptime_seconds: first_number(data, &["uptime", "uptime_seconds"]),
            monthly_bytes: number(data, "monthly_bytes"),
            tower_distance_km: number(data, "tower_distance_km"),
            carrier_aggregation: first_text(data, &["carrier_aggregation"]),
            cell_id_4g: first_text(data, &["CELL_ID"]),
            cell_id_5g: first_text(data, &["CELL_ID_5G"]),
            bandwidth_4g: first_text(data, &["bandwidth", "BANDWIDTH"]),
            bandwidth_5g: first_text(data, &["bandwidth_5g", "BANDWIDTH_5G"]),
            rssi_4g: number(data, "RSSI"),
            rssi_5g: number(data, "RSSI_5G"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn details_keep_what_was_sent_and_leave_the_rest_empty() {
        let data = json!({
            "currentband": "3+20", "PCI": "11", "CELL_ID": "0ABCD12", "FREQ": "1500",
            "currentband_5g": "78", "RSRP_5G": "-95", "PCI_5G": "21", "FREQ_5G": "630000",
            "RSSI_5G": "-71", "lte_info": "1500,12,-94,-10,14", "uptime": "9000",
        });
        let status = from_signal(data.as_object().unwrap());
        assert_eq!(status.details.rssi_5g, Some(-71.0));
        assert_eq!(status.details.cell_id_4g.as_deref(), Some("0ABCD12"));
        assert_eq!(status.details.uptime_seconds, Some(9000.0));
        assert_eq!(status.scan.nr.unwrap().channel, "630000");
        assert_eq!(status.scan.lte.band, "B3+B20");
        assert_eq!(status.scan.neighbors.len(), 1);
        assert_eq!((status.details.monthly_bytes, status.details.tower_distance_km), (None, None));
        assert_eq!(status.details.model, None);

        let empty = from_signal(&Reply::new());
        assert!(empty.scan.nr.is_none());
        assert_eq!(empty.details, Details::default());
    }
}
