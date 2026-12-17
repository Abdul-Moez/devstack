//! The window's pages. Each draws from the `Snapshot` (and `Probe`) the background threads
//! build and pushes `Action`s; nothing here reads the disk, lists processes or waits.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use anyhow::Result;
use eframe::egui::{self, Align, Layout, Margin, RichText, Sense, Ui};
use serde_json::{json, Value};

use super::menu::{tool_label, Action, SiteEdit};
use super::theme::{self, icon, Kind, Light, Msg, Tone, SMALL};
use super::{GuiApp, Outcome, Page, Probe, Row, SiteInfo, PREF_KEYS};
use crate::core::App;
use crate::settings::{changed_keys, get_dotted, set_dotted};
use crate::util::{fwd, parse_version, valid_name};

/// "PHP 7.4.33", "MariaDB 11.4.13", "Node.js 20.20.2" for a tool + version folder.
fn version_label(tool: &str, folder: &str) -> String {
    let number = parse_version(folder).unwrap_or_else(|| {
        let digits: String =
            folder.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
        if digits.is_empty() {
            folder.to_string()
        } else {
            digits
        }
    });
    let name = match tool {
        "php" => "PHP",
        "mysql" if folder.contains("mariadb") => "MariaDB",
        "mysql" => "MySQL",
        "postgresql" => "PostgreSQL",
        "nodejs" => "Node.js",
        "python" => "Python",
        other => other,
    };
    format!("{name} {number}")
}

fn line_color(line: &str) -> egui::Color32 {
    if line.contains("ERROR") || line.contains("FAILED") {
        theme::led_err()
    } else if line.contains("WARNING") {
        theme::led_warn()
    } else {
        theme::text_2()
    }
}

fn uptime(secs: u64) -> String {
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min", secs / 60),
        3600..=86_399 => format!("{} h {} min", secs / 3600, secs % 3600 / 60),
        _ => format!("{} d {} h", secs / 86_400, secs % 86_400 / 3600),
    }
}

fn when(secs: u64) -> String {
    let t =
        chrono::DateTime::from_timestamp(i64::try_from(secs).unwrap_or(0), 0).map(|t| t.with_timezone(&chrono::Local));
    match t {
        Some(t) if t.date_naive() == chrono::Local::now().date_naive() => format!("today {}", t.format("%H:%M")),
        Some(t) => t.format("%d %b %H:%M").to_string(),
        None => String::new(),
    }
}

/// The folder a site is served from, as short as it can be said ("www/shop/public").
fn served_from(site: &crate::sites::Site) -> String {
    let full = fwd(&site.docroot);
    let project = fwd(&site.path);
    match (full.strip_prefix(&project), project.rsplit('/').next()) {
        (Some(rest), Some(name)) => format!("www/{name}{rest}"),
        _ => full,
    }
}

fn web_name(web: &str) -> &'static str {
    match web {
        "apache" => "Apache",
        "nginx" => "Nginx",
        _ => "the web server",
    }
}

mod databases;
mod install;
mod logs;
mod new_project;
mod php;
mod services;
mod settings;
mod sites;
mod tools;
pub(super) use settings::Prefs;
pub(super) use sites::SiteDraft;
