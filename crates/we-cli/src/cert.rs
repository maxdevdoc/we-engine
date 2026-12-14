//! Dev TLS leaf for `we serve --https`: make sure the leaf certificate covers every address a phone may use
//! for this Mac right now (all non-loopback IPv4s of physical interfaces + 127.0.0.1 + localhost +
//! `<LocalHostName>.local`). When it does not, a new leaf is issued with the dev CA next to it
//! (`ca.crt` + `ca.key`, already trusted on the phones) by shelling out to `openssl`.
//!
//! - The old leaf is kept as `<name>.crt.bak-<unix ms>`; the leaf key is reused (created only if missing).
//! - The CA key is only ever passed to `openssl` by path: never copied or written anywhere.
//! - SANs of the old leaf are kept (union), so going back to a previous network keeps working.

use crate::errors::{WeError, WeResult};
use crate::util::unix_ms;
use serde_json::{Value, json};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// subjectAltName entries we care about.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sans {
    pub ips: Vec<Ipv4Addr>,
    pub dns: Vec<String>,
}

impl Sans {
    fn push_ip(&mut self, ip: Ipv4Addr) {
        if !self.ips.contains(&ip) {
            self.ips.push(ip);
        }
    }
    fn push_dns(&mut self, d: &str) {
        if !self.dns.iter().any(|x| x.eq_ignore_ascii_case(d)) {
            self.dns.push(d.to_string());
        }
    }
    /// Entries of `want` that `self` lacks.
    pub fn missing(&self, want: &Sans) -> Sans {
        let mut m = Sans::default();
        for ip in &want.ips {
            if !self.ips.contains(ip) {
                m.push_ip(*ip);
            }
        }
        for d in &want.dns {
            if !self.dns.iter().any(|x| x.eq_ignore_ascii_case(d)) {
                m.push_dns(d);
            }
        }
        m
    }
    pub fn is_empty(&self) -> bool {
        self.ips.is_empty() && self.dns.is_empty()
    }
    pub fn union(&self, o: &Sans) -> Sans {
        let mut u = self.clone();
        o.ips.iter().for_each(|i| u.push_ip(*i));
        o.dns.iter().for_each(|d| u.push_dns(d));
        u
    }
    /// `IP:1.2.3.4,DNS:localhost` for an openssl ext file.
    pub fn to_openssl(&self) -> String {
        self.ips
            .iter()
            .map(|i| format!("IP:{i}"))
            .chain(self.dns.iter().map(|d| format!("DNS:{d}")))
            .collect::<Vec<_>>()
            .join(",")
    }
    pub fn to_json(&self) -> Value {
        json!(self.ips.iter().map(|i| i.to_string()).chain(self.dns.iter().cloned()).collect::<Vec<_>>())
    }
}

/// DER length at `d[i..]` -> (length, header bytes consumed).
fn der_len(d: &[u8], i: usize) -> Option<(usize, usize)> {
    let b = *d.get(i)?;
    if b < 0x80 {
        return Some((b as usize, 1));
    }
    let n = (b & 0x7f) as usize;
    if n == 0 || n > 4 {
        return None;
    }
    let mut l = 0usize;
    for k in 0..n {
        l = (l << 8) | *d.get(i + 1 + k)? as usize;
    }
    Some((l, 1 + n))
}

/// subjectAltName (OID 2.5.29.17) of a DER certificate: iPAddress (v4) and dNSName entries.
pub fn parse_sans(der: &[u8]) -> Option<Sans> {
    const OID: [u8; 5] = [0x06, 0x03, 0x55, 0x1d, 0x11];
    let p = der.windows(5).position(|w| w == OID)? + 5;
    let mut i = p;
    if der.get(i) == Some(&0x01) {
        i += 3; // critical BOOLEAN
    }
    if der.get(i) != Some(&0x04) {
        return None;
    }
    let (_, h) = der_len(der, i + 1)?;
    i += 1 + h;
    if der.get(i) != Some(&0x30) {
        return None;
    }
    let (seq, h) = der_len(der, i + 1)?;
    i += 1 + h;
    let end = (i + seq).min(der.len());
    let mut s = Sans::default();
    while i < end {
        let tag = der[i];
        let (l, h) = der_len(der, i + 1)?;
        let v = der.get(i + 1 + h..i + 1 + h + l)?;
        match tag {
            0x87 if l == 4 => s.push_ip(Ipv4Addr::new(v[0], v[1], v[2], v[3])),
            0x82 => s.push_dns(&String::from_utf8_lossy(v)),
            _ => {}
        }
        i += 1 + h + l;
    }
    Some(s)
}

/// SANs of the first certificate in a PEM file.
pub fn cert_sans(cert: &Path) -> Option<Sans> {
    use rustls_pki_types::{CertificateDer, pem::PemObject};
    let c = CertificateDer::pem_file_iter(cert).ok()?.next()?.ok()?;
    parse_sans(c.as_ref())
}

/// Non-loopback, non-link-local IPv4s of physical interfaces (`en*`), in `ifconfig -l` order with en0 first.
/// `WE_LAN_IP` (comma-separated) overrides. VPN tunnels (utun*), bridges and AWDL are skipped: phones on the
/// LAN can't reach them.
pub fn physical_ipv4s() -> Vec<(String, Ipv4Addr)> {
    if let Ok(v) = std::env::var("WE_LAN_IP") {
        let ips: Vec<_> = v
            .split(',')
            .filter_map(|s| s.trim().parse().ok())
            .map(|ip| ("WE_LAN_IP".to_string(), ip))
            .collect();
        if !ips.is_empty() {
            return ips;
        }
    }
    let names = Command::new("ifconfig")
        .arg("-l")
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default();
    let mut ifs: Vec<String> = names
        .split_whitespace()
        .filter(|n| n.starts_with("en") && n[2..].chars().all(|c| c.is_ascii_digit()))
        .map(String::from)
        .collect();
    if ifs.is_empty() {
        ifs = vec!["en0".into(), "en1".into()];
    }
    ifs.sort_by_key(|n| n[2..].parse::<u32>().unwrap_or(99));
    let mut out = vec![];
    for n in ifs {
        let Ok(o) = Command::new("ipconfig")
            .args(["getifaddr", &n])
            .stderr(Stdio::null())
            .output()
        else {
            continue;
        };
        if let Ok(ip) = String::from_utf8_lossy(&o.stdout).trim().parse::<Ipv4Addr>()
            && !ip.is_loopback()
            && !ip.is_unspecified()
            && !ip.is_link_local()
            && !out.iter().any(|(_, x)| *x == ip)
        {
            out.push((n, ip));
        }
    }
    out
}

/// What the leaf must cover now: physical IPv4s + 127.0.0.1 + localhost + `<LocalHostName>.local`.
pub fn wanted_sans() -> Sans {
    let mut s = Sans::default();
    for (_, ip) in physical_ipv4s() {
        s.push_ip(ip);
    }
    s.push_ip(Ipv4Addr::LOCALHOST);
    s.push_dns("localhost");
    if let Some(h) = crate::run::local_hostname() {
        s.push_dns(&format!("{h}.local"));
    }
    s
}

/// `WE_OPENSSL`, else Homebrew OpenSSL, else the system LibreSSL.
pub fn find_openssl() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("WE_OPENSSL")
        && !p.trim().is_empty()
    {
        return crate::util::which(p.trim());
    }
    [
        "/opt/homebrew/bin/openssl",
        "/usr/local/bin/openssl",
        "/usr/bin/openssl",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.is_file())
}

fn ossl(bin: &Path, args: &[&str]) -> WeResult<()> {
    let o = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| WeError::new("WE-0205", format!("{}: {e}", bin.display())))?;
    if !o.status.success() {
        return Err(WeError::new(
            "WE-0205",
            format!(
                "openssl {} failed: {}",
                args.first().unwrap_or(&""),
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        )
        .detail(json!({ "openssl": bin, "args": args })));
    }
    Ok(())
}

/// Leaf still valid for at least a week? (`openssl x509 -checkend`); `None` if openssl is unavailable.
fn valid_for_a_week(openssl: Option<&Path>, cert: &Path) -> Option<bool> {
    let st = Command::new(openssl?)
        .args(["x509", "-noout", "-checkend", "604800", "-in"])
        .arg(cert)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .ok()?;
    Some(st.success())
}

/// Makes sure `cert` covers `want`; reissues it with the CA in `ca_dir` when not.
/// Returns `{status: "ok"|"reissued"|"uncovered", sans, added?, backup?, ...}`.
/// `uncovered` = SANs missing but no CA next to the cert (custom --cert): caller warns with WE-0203.
pub fn ensure_leaf(
    cert: &Path,
    key: &Path,
    ca_dir: &Path,
    want: &Sans,
    openssl: Option<&Path>,
) -> WeResult<Value> {
    let have = cert_sans(cert);
    let missing = have.as_ref().map(|h| h.missing(want)).unwrap_or_else(|| want.clone());
    let expiring = have.is_some() && valid_for_a_week(openssl, cert) == Some(false);
    if have.is_some() && missing.is_empty() && !expiring {
        return Ok(json!({ "status": "ok", "cert": cert, "sans": have.unwrap_or_default().to_json() }));
    }
    let (ca_crt, ca_key) = (ca_dir.join("ca.crt"), ca_dir.join("ca.key"));
    if !ca_crt.is_file() || !ca_key.is_file() {
        if have.is_none() {
            return Err(WeError::new(
                "WE-0201",
                format!("{} unreadable and no dev CA in {} to issue one", cert.display(), ca_dir.display()),
            ));
        }
        return Ok(json!({ "status": "uncovered", "cert": cert, "missing": missing.to_json(),
                          "why": format!("no ca.crt + ca.key in {}", ca_dir.display()) }));
    }
    let Some(bin) = openssl else {
        return Err(WeError::new(
            "WE-0205",
            format!("leaf {} lacks {} and openssl was not found", cert.display(), missing.to_openssl()),
        ));
    };
    let sans = have.clone().unwrap_or_default().union(want);
    let tmp = std::env::temp_dir().join(format!("we-cert-{}-{}", std::process::id(), unix_ms()));
    std::fs::create_dir_all(&tmp).map_err(|e| WeError::new("WE-0205", format!("{}: {e}", tmp.display())))?;
    let res = (|| -> WeResult<Value> {
        let s = |p: &Path| p.to_string_lossy().into_owned();
        if !key.is_file() {
            ossl(bin, &["genrsa", "-out", &s(key), "2048"])?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(key, std::fs::Permissions::from_mode(0o600));
            }
        }
        let ext = tmp.join("ext.cnf");
        std::fs::write(
            &ext,
            format!(
                "subjectAltName={}\nextendedKeyUsage=serverAuth\nbasicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\n",
                sans.to_openssl()
            ),
        )
        .map_err(|e| WeError::new("WE-0205", e.to_string()))?;
        let csr = tmp.join("leaf.csr");
        let out = tmp.join("leaf.crt");
        let cn = format!("/CN={}", sans.ips.first().map(|i| i.to_string()).unwrap_or_else(|| "localhost".into()));
        ossl(bin, &["req", "-new", "-key", &s(key), "-subj", &cn, "-out", &s(&csr)])?;
        let serial = format!("0x{:x}{:04x}", unix_ms(), std::process::id() & 0xffff);
        // 825 days: the longest validity iOS accepts for TLS server certs from a user-installed CA.
        ossl(
            bin,
            &[
                "x509", "-req", "-sha256", "-days", "825", "-in", &s(&csr), "-CA", &s(&ca_crt),
                "-CAkey", &s(&ca_key), "-set_serial", &serial, "-extfile", &s(&ext), "-out", &s(&out),
            ],
        )?;
        let got = cert_sans(&out).unwrap_or_default();
        if !got.missing(want).is_empty() {
            return Err(WeError::new("WE-0205", format!("issued leaf lacks {}", got.missing(want).to_openssl())));
        }
        let backup = if cert.is_file() {
            let name = cert.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "lan.crt".into());
            let b = cert.with_file_name(format!("{name}.bak-{}", unix_ms()));
            std::fs::copy(cert, &b).map_err(|e| WeError::new("WE-0205", format!("backup {}: {e}", b.display())))?;
            Some(b)
        } else {
            None
        };
        std::fs::copy(&out, cert).map_err(|e| WeError::new("WE-0205", format!("write {}: {e}", cert.display())))?;
        Ok(json!({
            "status": "reissued", "cert": cert, "sans": got.to_json(), "added": missing.to_json(),
            "expiring": expiring, "backup": backup, "ca": ca_crt, "openssl": bin,
        }))
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

/// `ensure_leaf` for `we serve --https` / `we run`: CA dir = the cert's directory. Logs one line.
pub fn ensure_for_serve(cert: &Path, key: &Path, quiet: bool) -> WeResult<Value> {
    let want = wanted_sans();
    let ca_dir = cert.parent().unwrap_or(Path::new("."));
    let r = ensure_leaf(cert, key, ca_dir, &want, find_openssl().as_deref())?;
    match r["status"].as_str() {
        Some("reissued") => eprintln!(
            "we serve: cert reissued {} (added {}; SANs {}; backup {})",
            cert.display(),
            r["added"],
            r["sans"],
            r["backup"].as_str().unwrap_or("-")
        ),
        Some("uncovered") => eprintln!(
            "we serve: WARNING {} does not cover {} ({}) — phones will reject it (WE-0203)",
            cert.display(),
            r["missing"],
            r["why"].as_str().unwrap_or("")
        ),
        _ if !quiet => eprintln!("we serve: cert ok {} covers {}", cert.display(), r["sans"]),
        _ => {}
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reissues_leaf_with_temp_ca() {
        let Some(bin) = find_openssl() else {
            eprintln!("skip: no openssl");
            return;
        };
        let d = std::env::temp_dir().join(format!("we-cert-test-{}-{}", std::process::id(), unix_ms()));
        std::fs::create_dir_all(&d).unwrap();
        let p = |n: &str| d.join(n).to_string_lossy().into_owned();
        // throwaway CA
        ossl(&bin, &["genrsa", "-out", &p("ca.key"), "2048"]).unwrap();
        std::fs::write(d.join("ca.cnf"), "[req]\ndistinguished_name=dn\n[dn]\n[v3]\nbasicConstraints=critical,CA:TRUE\nkeyUsage=keyCertSign,cRLSign\n").unwrap();
        ossl(&bin, &["req", "-x509", "-new", "-key", &p("ca.key"), "-subj", "/CN=we test CA", "-days", "2",
                     "-config", &p("ca.cnf"), "-extensions", "v3", "-out", &p("ca.crt")]).unwrap();
        // old leaf covering only 10.0.0.1 + localhost
        let mut old = Sans::default();
        old.push_ip(Ipv4Addr::new(10, 0, 0, 1));
        old.push_dns("localhost");
        let (cert, key) = (d.join("lan.crt"), d.join("lan.key"));
        let r = ensure_leaf(&cert, &key, &d, &old, Some(&bin)).unwrap();
        assert_eq!(r["status"], "reissued", "{r}");
        assert!(key.is_file() && r["backup"].is_null());
        assert_eq!(cert_sans(&cert).unwrap(), old);
        // same wish -> ok, untouched
        assert_eq!(ensure_leaf(&cert, &key, &d, &old, Some(&bin)).unwrap()["status"], "ok");
        // network changed: new IP + mDNS name -> reissued, old SANs kept, backup written, chain verifies
        let mut want = Sans::default();
        want.push_ip(Ipv4Addr::new(172, 20, 10, 2));
        want.push_ip(Ipv4Addr::LOCALHOST);
        want.push_dns("Test-Mac.local");
        let r = ensure_leaf(&cert, &key, &d, &want, Some(&bin)).unwrap();
        assert_eq!(r["status"], "reissued", "{r}");
        assert_eq!(r["added"], json!(["172.20.10.2", "127.0.0.1", "Test-Mac.local"]));
        let got = cert_sans(&cert).unwrap();
        assert!(got.missing(&want).is_empty() && got.missing(&old).is_empty(), "{got:?}");
        assert!(Path::new(r["backup"].as_str().unwrap()).is_file());
        let v = Command::new(&bin).args(["verify", "-CAfile", &p("ca.crt"), &p("lan.crt")]).output().unwrap();
        assert!(v.status.success(), "{}", String::from_utf8_lossy(&v.stdout));
        // the CA key was not copied anywhere
        let keys = std::fs::read_dir(&d).unwrap().flatten()
            .filter(|e| std::fs::read(e.path()).is_ok_and(|b| b == std::fs::read(d.join("ca.key")).unwrap()))
            .count();
        assert_eq!(keys, 1);
        // server config loads the new pair
        assert!(crate::serve::tls_config(&cert, &key).is_ok());
        // no CA next to a custom cert -> "uncovered", not an error
        let other = d.join("custom");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::copy(&cert, other.join("x.crt")).unwrap();
        let mut more = want.clone();
        more.push_ip(Ipv4Addr::new(192, 168, 7, 7));
        let r = ensure_leaf(&other.join("x.crt"), &key, &other, &more, Some(&bin)).unwrap();
        assert_eq!(r["status"], "uncovered");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sans_missing_and_openssl_string() {
        let mut a = Sans::default();
        a.push_ip(Ipv4Addr::new(1, 2, 3, 4));
        a.push_dns("LocalHost");
        let mut b = a.clone();
        b.push_dns("localhost");
        b.push_ip(Ipv4Addr::new(5, 6, 7, 8));
        assert_eq!(a.missing(&b).to_openssl(), "IP:5.6.7.8");
        assert_eq!(a.union(&b).to_openssl(), "IP:1.2.3.4,IP:5.6.7.8,DNS:LocalHost");
    }
}
