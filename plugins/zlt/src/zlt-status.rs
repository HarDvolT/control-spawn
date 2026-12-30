//! Reads the router's status once and prints it. Changes nothing and saves nothing.

use std::io::{self, Write};
use std::process::ExitCode;

use controlspawn_zlt::client::RouterClient;
use controlspawn_zlt::error::RouterError;
use controlspawn_zlt::net::HttpsTransport;
use controlspawn_zlt::protocol::cells::Cell;
use controlspawn_zlt::protocol::devices::ConnectedDevice;
use controlspawn_zlt::protocol::request::hex;
use controlspawn_zlt::protocol::signal::{Link, advice, verdict};
use controlspawn_zlt::protocol::status::Status;
use controlspawn_zlt::protocol::value::printable;
use zeroize::Zeroizing;

const HELP: &str = "\
Reads the status of a ZLT X17M router once and prints it. It changes nothing.

  zlt-status [ADDRESS] [--private]

  ADDRESS     The router's address, as you type it in the browser, without https://
              You are asked for it if you leave it out.
  --private   Also print cell ids, device names and addresses. Don't post that part online.

The password is asked for and never saved. Close Control Spawn, the router widget and the
router's web page first: the router allows one login at a time.";

fn main() -> ExitCode {
    let (mut address, mut private) = (None, false);
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            "--private" => private = true,
            other if !other.starts_with('-') && address.is_none() => address = Some(argument),
            // Not repeated on screen, in case somebody typed the password here.
            _ => {
                eprintln!("I don't know one of those options. The password is asked for later.\n\n{HELP}");
                return ExitCode::from(2);
            }
        }
    }
    // Started with a double click: keep the window open at the end.
    let double_clicked = address.is_none();
    let result = run(address, private);
    if let Err(message) = &result {
        eprintln!("\n{message}");
    }
    if double_clicked {
        let _ = ask("\nPress Enter to close. ");
    }
    if result.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn run(address: Option<String>, private: bool) -> Result<(), String> {
    let address = match address {
        Some(address) => address,
        None => ask("Router address (as you type it in the browser): ").map_err(|_| "No address was given.")?,
    };
    let transport = HttpsTransport::new(address.trim(), None).map_err(|error| explain(&error))?;
    let password = rpassword::prompt_password("Router password (nothing shows while you type): ")
        .map(Zeroizing::new)
        .map_err(|_| "The password couldn't be read. Run this in a normal terminal window.")?;
    let mut client = RouterClient::new(transport, password).map_err(|error| explain(&error))?;

    println!("Asking the router...");
    let status = client.status().map_err(|error| explain(&error))?;
    let devices = client.devices();

    print_status(&status);
    match &devices {
        Ok(Some(devices)) => row("Devices", &devices.len().to_string()),
        Ok(None) => row("Devices", "the router sent no list"),
        Err(error) => row("Devices", &error.to_string()),
    }
    if private {
        print_private(&status, devices.ok().flatten().unwrap_or_default().as_slice());
        if let Some(fingerprint) = client.transport().fingerprint() {
            row("Certificate", &hex(&fingerprint));
        }
    }
    println!(
        "\nThe router may keep this login open for a while. If it says it is logged in elsewhere, wait and try again."
    );
    Ok(())
}

fn ask(question: &str) -> io::Result<String> {
    print!("{question}");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(answer)
}

fn explain(error: &RouterError) -> String {
    let hint = match error {
        RouterError::InvalidAddress => "Type only the address, without https:// or anything after it.",
        RouterError::LoginRefused(_) => {
            "Check the password. Don't try many times in a row, the router may lock the login."
        }
        RouterError::LoggedInElsewhere | RouterError::SessionRejected => {
            "Close Control Spawn, the router widget and the router's web page, wait a few minutes and try again."
        }
        RouterError::Unreachable(_) => "Check the address, and that this PC is on the router's network.",
        _ => "",
    };
    format!("{error}.\n{hint}")
}

/// Text from the router goes through `printable`, so it can't play tricks with the terminal.
fn row(name: &str, value: &str) {
    println!("  {name:<18} {}", printable(value));
}

fn or_unknown(value: Option<String>) -> String {
    value.filter(|value| !value.is_empty()).unwrap_or_else(|| "not reported".to_owned())
}

fn print_status(status: &Status) {
    let (summary, details) = (&status.summary, &status.details);
    println!("\nRouter status");
    row("Network", &summary.network);
    row("Operator", &or_unknown(Some(summary.operator.clone())));
    row("Band", &or_unknown(Some(summary.band.clone())));
    row("Bars", &format!("{} of 5", summary.bars));
    row("Score", &or_unknown(summary.score.map(|score| format!("{score} of 100"))));
    row("Rating", &or_unknown(summary.rating.map(|rating| rating.name().to_owned())));
    row("In words", &format!("{}. {}", verdict(summary.rating), advice(summary.rating).replace('…', "...")));
    print_link("5G", &summary.nr);
    print_link("4G", &summary.lte);
    row("Model", &or_unknown(details.model.clone()));
    row("Running for", &or_unknown(details.uptime_seconds.map(|seconds| format!("{:.1} hours", seconds / 3600.0))));
    row("Data this month", &or_unknown(details.monthly_bytes.map(|bytes| format!("{:.1} GB", bytes / 1e9))));
    row("Nearby cells", &status.scan.neighbors.len().to_string());
}

fn print_link(name: &str, link: &Link) {
    let show = |value: Option<f64>, unit| value.map_or("?".to_owned(), |value| format!("{value} {unit}"));
    let text = if link.present() {
        format!(
            "strength {}, quality {}, over noise {}",
            show(link.rsrp, "dBm"),
            show(link.rsrq, "dB"),
            show(link.sinr, "dB")
        )
    } else {
        "not connected".to_owned()
    };
    row(name, &text);
}

fn print_private(status: &Status, devices: &[ConnectedDevice]) {
    println!("\nPrivate details (these can show where you live, so don't post them)");
    let known = |text: &str| if text.is_empty() { "?".to_owned() } else { text.to_owned() };
    let cell = |cell: &Cell, id: &Option<String>| {
        format!(
            "band {}, PCI {}, channel {}, cell id {}",
            known(&cell.band),
            known(&cell.pci),
            known(&cell.channel),
            or_unknown(id.clone())
        )
    };
    if let Some(nr) = &status.scan.nr {
        row("5G cell", &cell(nr, &status.details.cell_id_5g));
    }
    row("4G cell", &cell(&status.scan.lte, &status.details.cell_id_4g));
    row("Network code", &or_unknown(Some(status.scan.plmn.clone())));
    for neighbor in &status.scan.neighbors {
        row("Nearby cell", &format!("{} PCI {}, channel {}", neighbor.radio.name(), neighbor.pci, neighbor.channel));
    }
    for device in devices {
        let name = device.name.as_deref().unwrap_or("(no name)");
        row("Device", &format!("{name}, {}, {}, {} {}", device.ip, device.mac, device.link, device.vendor));
    }
}
