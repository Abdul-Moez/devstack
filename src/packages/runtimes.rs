use super::*;
/// Python from the official NuGet package (python.org's release managers publish it). Unlike
/// the "embeddable" zip it's a full Python with pip and venv. NuGet lists a SHA-512 per package.
pub(super) fn python_nuget(series: &str) -> Result<Resolved> {
    let index = http_json("https://api.nuget.org/v3-flatcontainer/python/index.json")?;
    let prefix = format!("{series}.");
    let version = index["versions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|v| v.starts_with(&prefix) && !v.contains('-')) // no pre-releases
        .max_by_key(|v| version_key(v))
        .ok_or_else(|| package_err(format!("No Python {series} release on nuget.org.")))?
        .to_string();
    let reg = http_json(&format!("https://api.nuget.org/v3/registration5-semver1/python/{version}.json"))?;
    let entry = http_json(s(&reg, "catalogEntry"))?;
    if !s(&entry, "packageHashAlgorithm").eq_ignore_ascii_case("SHA512") {
        return Err(package_err(format!("nuget.org lists no SHA-512 for Python {version}.")));
    }
    let hash = base64::engine::general_purpose::STANDARD
        .decode(s(&entry, "packageHash"))
        .map_err(|e| package_err(format!("Bad checksum for Python {version} on nuget.org: {e}")))?;
    Ok(Resolved {
        url: format!("https://api.nuget.org/v3-flatcontainer/python/{version}/python.{version}.nupkg"),
        folder: format!("python-{version}"),
        sha256: None,
        sha512: Some(hex(&hash)),
        filename: Some(format!("python-{version}.zip")),
    })
}

pub(super) fn node(src: &Value) -> Result<Resolved> {
    let major = src
        .get("major")
        .map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))
        .unwrap_or_else(|| "lts".into());
    let idx = http_json("https://nodejs.org/dist/index.json")?;
    for r in idx.as_array().into_iter().flatten() {
        let has_zip = r["files"].as_array().map(|f| f.iter().any(|x| x == "win-x64-zip")).unwrap_or(false);
        let v = s(r, "version");
        let lts = r.get("lts").map(|l| !(l.is_null() || l == &Value::Bool(false))).unwrap_or(false);
        if has_zip && ((major == "lts" && lts) || v.starts_with(&format!("v{major}."))) {
            let file = format!("node-{v}-win-x64.zip");
            return Ok(Resolved {
                url: format!("https://nodejs.org/dist/{v}/{file}"),
                folder: format!("node-{}", v.trim_start_matches('v')),
                sha256: Some(published_sha256(&format!("https://nodejs.org/dist/{v}/SHASUMS256.txt"), &file)?),
                sha512: None,
                filename: None,
            });
        }
    }
    Err(package_err(format!("No Node.js {major} release found.")))
}

pub(super) fn go() -> Result<Resolved> {
    let rels = http_json("https://go.dev/dl/?mode=json")?;
    for r in rels.as_array().into_iter().flatten().filter(|r| r["stable"].as_bool().unwrap_or(false)) {
        for f in r["files"].as_array().into_iter().flatten() {
            if s(f, "os") == "windows" && s(f, "arch") == "amd64" && s(f, "kind") == "archive" {
                return Ok(Resolved {
                    url: format!("https://go.dev/dl/{}", s(f, "filename")),
                    folder: s(r, "version").replacen("go", "go-", 1),
                    sha256: f.get("sha256").and_then(Value::as_str).map(str::to_string),
                    sha512: None,
                    filename: Some(s(f, "filename").to_string()),
                });
            }
        }
    }
    Err(package_err("No stable Go release found."))
}
