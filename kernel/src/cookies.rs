//! Cookie peramban. Hanya disimpan di RAM (hilang saat reboot).

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use spin::Mutex;

struct Cookie {
    name: String,
    value: String,
    domain: String,
    host_only: bool,
    path: String,
    secure: bool,
}

static JAR: Mutex<Vec<Cookie>> = Mutex::new(Vec::new());
const MAX_COOKIES: usize = 100;

fn domain_match(host: &str, domain: &str) -> bool {
    host == domain || host.strip_suffix(domain).is_some_and(|p| p.ends_with('.'))
}

/// Tanpa daftar akhiran publik: tolak domain seperti "com" atau "co.id".
fn domain_allowed(domain: &str) -> bool {
    let labels: Vec<&str> = domain.split('.').collect();
    labels.len() > 2 || (labels.len() == 2 && labels[0].len() > 3)
}

/// Proses satu header `Set-Cookie` dari `host`.
pub fn set(host: &str, path: &str, tls: bool, header: &str) {
    if header.len() > 4096 || header.chars().any(|c| c.is_control()) {
        return;
    }
    let host = host.to_ascii_lowercase();
    let mut parts = header.split(';');
    let Some((name, value)) = parts.next().and_then(|p| p.split_once('=')) else { return };
    let (name, value) = (name.trim(), value.trim());
    if name.is_empty() {
        return;
    }
    let dir = path.split('?').next().unwrap_or("/");
    let dir = match dir.rfind('/') {
        Some(0) | None => "/",
        Some(i) => &dir[..i],
    };
    let mut c = Cookie {
        name: String::from(name),
        value: String::from(value),
        domain: host.clone(),
        host_only: true,
        path: String::from(dir),
        secure: false,
    };
    let mut remove = value.is_empty();
    for p in parts {
        let (k, v) = p.split_once('=').unwrap_or((p, ""));
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "domain" => {
                let d = v.trim_start_matches('.').to_ascii_lowercase();
                if !domain_match(&host, &d) {
                    return;
                }
                if domain_allowed(&d) {
                    c.domain = d;
                    c.host_only = false;
                }
            }
            "path" if v.starts_with('/') => c.path = String::from(v),
            "secure" => c.secure = true,
            "max-age" => remove |= v.parse::<i64>().is_ok_and(|n| n <= 0),
            _ => {}
        }
    }
    // cookie Secure tidak boleh dibuat atau ditimpa lewat http://
    let mut jar = JAR.lock();
    let same = |o: &Cookie| o.name == c.name && o.domain == c.domain && o.path == c.path;
    if !tls && (c.secure || jar.iter().any(|o| same(o) && o.secure)) {
        return;
    }
    jar.retain(|o| !same(o));
    if !remove {
        if jar.len() >= MAX_COOKIES {
            jar.remove(0);
        }
        jar.push(c);
    }
}

/// Isi header `Cookie` untuk permintaan ke `host` + `path`.
pub fn header(host: &str, path: &str, tls: bool) -> Option<String> {
    let host = host.to_ascii_lowercase();
    let path = path.split('?').next().unwrap_or("/");
    let list: Vec<String> = JAR
        .lock()
        .iter()
        .filter(|c| if c.host_only { c.domain == host } else { domain_match(&host, &c.domain) })
        .filter(|c| {
            path.strip_prefix(c.path.as_str())
                .is_some_and(|rest| rest.is_empty() || c.path.ends_with('/') || rest.starts_with('/'))
        })
        .filter(|c| tls || !c.secure)
        .map(|c| format!("{}={}", c.name, c.value))
        .collect();
    (!list.is_empty()).then(|| list.join("; "))
}
