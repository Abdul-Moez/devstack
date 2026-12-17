use super::*;
/// The first URL that answers a HEAD request with success.
pub(super) fn first_available(urls: &[&str]) -> Option<String> {
    urls.iter()
        .find(|u| client().head(**u).timeout(SMALL_TIMEOUT).send().is_ok_and(|r| r.status().is_success()))
        .map(|u| (*u).to_string())
}

pub(super) fn github(src: &Value, tool: &str) -> Result<Resolved> {
    let repo = s(src, "repo");
    let rel = http_json(&format!("https://api.github.com/repos/{repo}/releases/latest"))?;
    let re = Regex::new(s(src, "asset")).map_err(|e| package_err(format!("bad asset regex: {e}")))?;
    let tag = s(&rel, "tag_name").to_string();
    let assets = rel["assets"].as_array().cloned().unwrap_or_default();
    for a in &assets {
        let name = s(a, "name");
        if re.is_match(name) {
            let digest = s(a, "digest");
            let version = parse_version(&tag).or_else(|| parse_version(name)).unwrap_or_else(|| tag.clone());
            return Ok(Resolved {
                url: s(a, "browser_download_url").to_string(),
                folder: format!("{tool}-{version}"),
                sha256: digest.strip_prefix("sha256:").map(str::to_string),
                sha512: None,
                filename: Some(name.to_string()),
            });
        }
    }
    let names: Vec<&str> = assets.iter().map(|a| s(a, "name")).collect();
    Err(package_err(format!(
        "No asset matching {} in {repo} {tag}. Assets: {}. Fix the regex in usr/packages.json.",
        s(src, "asset"),
        names.join(", ")
    )))
}

pub(super) fn scrape(src: &Value, tool: &str) -> Result<Resolved> {
    // The regex either captures a link (group 1) or named groups used by url_template,
    // e.g. {version}, {series} (derived), or any (?P<name>...) group.
    let page = s(src, "page");
    let html = String::from_utf8_lossy(&http_get(page, Some(page))?).into_owned();
    let re = Regex::new(s(src, "pattern")).map_err(|e| package_err(format!("bad pattern: {e}")))?;
    let idx = src.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
    let caps = re.captures_iter(&html).nth(idx).ok_or_else(|| {
        package_err(format!(
            "Couldn't find a download on {page}. The page may have changed; edit the pattern in usr/packages.json."
        ))
    })?;
    let first = caps.get(1).or_else(|| caps.get(0)).map(|m| m.as_str().to_string()).unwrap_or_default();
    let (url, version) = if let Some(tpl) = src.get("url_template").and_then(Value::as_str) {
        let mut vars: Vec<(String, String)> = re
            .capture_names()
            .flatten()
            .filter_map(|n| caps.name(n).map(|m| (n.to_string(), m.as_str().to_string())))
            .collect();
        let version = vars
            .iter()
            .find(|(k, _)| k == "version")
            .map(|(_, v)| v.clone())
            .or_else(|| parse_version(&first))
            .unwrap_or_else(|| first.clone());
        let series = version.split('.').take(2).collect::<Vec<_>>().join(".");
        for (k, v) in [("version", version.clone()), ("series", series), ("match", first.clone())] {
            if !vars.iter().any(|(n, _)| n == k) {
                vars.push((k.to_string(), v));
            }
        }
        let mut url = tpl.to_string();
        for (k, v) in &vars {
            url = url.replace(&format!("{{{k}}}"), v);
        }
        (url, version)
    } else {
        let url =
            reqwest::Url::parse(page).and_then(|b| b.join(&first)).map(|u| u.to_string()).unwrap_or(first.clone());
        let version = parse_version(&url_file(&url)).unwrap_or_else(|| "latest".into());
        (url, version)
    };
    Ok(Resolved { url, folder: format!("{tool}-{version}"), sha256: None, sha512: None, filename: None })
}

pub(super) fn url(src: &Value, tool: &str) -> Result<Resolved> {
    // "urls": the same file at several addresses, first one that exists wins (MySQL
    // moves a release from Downloads/ to archives/ once the next one is out).
    let url = match src.get("urls").and_then(Value::as_array) {
        Some(list) => {
            let list: Vec<&str> = list.iter().filter_map(Value::as_str).collect();
            first_available(&list)
                .ok_or_else(|| package_err(format!("None of these addresses answer: {}", list.join(", "))))?
        }
        None => s(src, "url").to_string(),
    };
    let folder = match s(src, "folder") {
        "" => format!("{tool}-{}", parse_version(&url_file(&url)).unwrap_or_else(|| "latest".into())),
        f => f.to_string(),
    };
    Ok(Resolved {
        sha256: src.get("sha256").and_then(Value::as_str).map(str::to_string),
        sha512: None,
        url,
        folder,
        filename: None,
    })
}
