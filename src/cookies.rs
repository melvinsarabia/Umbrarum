use crate::{Error, HeaderMap, HeaderValue, Method, Result, Url};
use cookie::{Cookie, SameSite};
use http::header::SET_COOKIE;
#[cfg(test)]
mod tests;
use std::{
    cmp::Reverse,
    collections::BTreeMap,
    net::IpAddr,
    time::{SystemTime, UNIX_EPOCH},
};

/// The site that initiated a request and how it will be used.
///
/// By default the request starts a direct top-level navigation to its own
/// site. Use [`SiteContext::Subresource`] for an embedded request.
#[derive(Clone, Default)]
#[non_exhaustive]
pub enum SiteContext {
    /// A direct top-level request.
    #[default]
    Direct,
    /// A top-level navigation initiated by this URL.
    Navigation(Url),
    /// A non-navigational request made on behalf of this URL.
    Subresource(Url),
}

/// Why a response cookie was rejected. Contains no cookie data.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CookieIssue {
    /// The field is invalid or larger than the supported cookie size.
    Malformed,
    /// The host, domain, public suffix, path or name prefix is invalid.
    Scope,
    /// A Secure cookie or a protected prefix would be weakened.
    Insecure,
    /// The schemeful site context disallows the cookie.
    CrossSite,
    /// A partition key cannot be represented by this session.
    Partitioned,
    /// The configured maximum number of stored cookies was reached.
    Capacity,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Key {
    pub name: String,
    pub domain: String,
    pub path: String,
    pub host_only: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Attributes {
    pub value: String,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: Option<SameSite>,
    pub expires: Option<i64>,
}

pub(crate) type Entries = BTreeMap<Key, Attributes>;

pub(crate) struct Jar {
    pub entries: Entries,
    created: BTreeMap<Key, u64>,
    sequence: u64,
    pub capacity: usize,
}

pub(crate) struct Access {
    site: (String, String),
    same_site: bool,
    navigation: bool,
    safe: bool,
}

fn site(url: &Url) -> (String, String) {
    let host = url.host_str().unwrap_or_default();
    let domain = if url.domain().is_some() {
        psl::domain_str(host).unwrap_or(host)
    } else {
        host
    };
    (url.scheme().into(), domain.into())
}

impl Access {
    pub(crate) fn new(url: &Url, context: &SiteContext, method: &Method) -> Self {
        let origin = match context {
            SiteContext::Direct => url,
            SiteContext::Navigation(from) | SiteContext::Subresource(from) => from,
        };
        let source = site(origin);
        Self {
            same_site: source == site(url),
            site: source,
            navigation: !matches!(context, SiteContext::Subresource(_)),
            safe: method.is_safe(),
        }
    }

    pub(crate) fn redirected(&mut self, url: &Url, method: &Method) {
        self.same_site &= self.site == site(url);
        self.safe = method.is_safe();
    }

    fn allows(&self, attrs: &Attributes) -> bool {
        self.same_site
            || match attrs.same_site.unwrap_or(SameSite::Lax) {
                SameSite::Strict => false,
                SameSite::Lax => self.navigation && self.safe,
                SameSite::None => attrs.secure,
            }
    }
}

pub(crate) fn now() -> i64 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    i64::try_from(secs).unwrap_or(i64::MAX)
}

fn domain_matches(host: &str, domain: &str) -> bool {
    host == domain
        || (host.parse::<IpAddr>().is_err()
            && host
                .strip_suffix(domain)
                .is_some_and(|prefix| prefix.ends_with('.')))
}

fn path_matches(path: &str, scope: &str) -> bool {
    path.strip_prefix(scope)
        .is_some_and(|tail| tail.is_empty() || scope.ends_with('/') || tail.starts_with('/'))
}

fn default_path(url: &Url) -> &str {
    match url.path().rsplit_once('/') {
        Some((prefix, _)) if !prefix.is_empty() => prefix,
        _ => "/",
    }
}

impl Key {
    #[cfg(feature = "browser")]
    pub(crate) fn possible_parent(&self, url: &Url) -> bool {
        url.domain()
            .is_some_and(|host| host != self.domain && domain_matches(host, &self.domain))
            && path_matches(url.path(), &self.path)
    }

    pub(crate) fn matches(&self, url: &Url) -> bool {
        url.host_str().is_some_and(|host| {
            (host == self.domain || (!self.host_only && domain_matches(host, &self.domain)))
                && path_matches(url.path(), &self.path)
        })
    }

    pub(crate) fn validate(&self, attrs: &Attributes) -> std::result::Result<(), CookieIssue> {
        if self.name.is_empty()
            || self.name.len().saturating_add(attrs.value.len()) > 4096
            || !self
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
            || !attrs
                .value
                .bytes()
                .all(|b| (0x21..=0x7e).contains(&b) && !matches!(b, b';' | b',' | b'\\'))
        {
            return Err(CookieIssue::Malformed);
        }
        if self.domain.is_empty()
            || self.domain.len() > 253
            || !self.path.starts_with('/')
            || self.path.len() > 4096
            || self.path.bytes().any(|b| b.is_ascii_control() || b == b';')
            || (!self.host_only
                && (psl::suffix_str(&self.domain) == Some(&self.domain)
                    || !matches!(url::Host::parse(&self.domain),Ok(url::Host::Domain(ref d)) if *d==self.domain)
                    || self
                        .domain
                        .split('.')
                        .any(|part| part.is_empty() || part.len() > 63)))
        {
            return Err(CookieIssue::Scope);
        }
        let lower = self.name.to_ascii_lowercase();
        if (lower.starts_with("__secure-")
            || lower.starts_with("__host-")
            || lower.starts_with("__http-")
            || attrs.same_site == Some(SameSite::None))
            && !attrs.secure
        {
            return Err(CookieIssue::Insecure);
        }
        if lower.starts_with("__host-") && (!self.host_only || self.path != "/")
            || (lower.starts_with("__http-") || lower.starts_with("__host-http-"))
                && !attrs.http_only
        {
            return Err(CookieIssue::Scope);
        }
        Ok(())
    }
}

impl Attributes {
    pub(crate) fn eligible(&self, url: &Url, access: &Access, time: i64) -> bool {
        self.expires.is_none_or(|expiry| expiry > time)
            && (!self.secure || url.scheme() == "https")
            && access.allows(self)
    }
}

fn parse(
    raw: &str,
    url: &Url,
    access: &Access,
    time: i64,
) -> std::result::Result<(Key, Attributes), CookieIssue> {
    if raw.len() > 8192 {
        return Err(CookieIssue::Malformed);
    }
    let c = Cookie::parse(raw).map_err(|_| CookieIssue::Malformed)?;
    if c.partitioned() == Some(true)
        || raw.split(';').skip(1).any(|v| {
            v.split('=')
                .next()
                .is_some_and(|k| k.trim().eq_ignore_ascii_case("partitioned"))
        })
    {
        return Err(CookieIssue::Partitioned);
    }
    let host = url.host_str().ok_or(CookieIssue::Scope)?;
    let domain = match c.domain() {
        None => host.into(),
        Some(d) => {
            let url::Host::Domain(parsed) = url::Host::parse(d).map_err(|_| CookieIssue::Scope)?
            else {
                return Err(CookieIssue::Scope);
            };
            if !domain_matches(host, &parsed) {
                return Err(CookieIssue::Scope);
            }
            parsed
        }
    };
    if c.name().to_ascii_lowercase().starts_with("__host-") && c.path() != Some("/") {
        return Err(CookieIssue::Scope);
    }
    let key = Key {
        name: c.name().to_owned(),
        domain,
        path: c
            .path()
            .filter(|p| p.starts_with('/'))
            .unwrap_or_else(|| default_path(url))
            .to_owned(),
        host_only: c.domain().is_none(),
    };
    let attrs = Attributes {
        value: c.value().to_owned(),
        secure: c.secure().unwrap_or(false),
        http_only: c.http_only().unwrap_or(false),
        same_site: c.same_site(),
        expires: c
            .max_age()
            .map(|age| time.saturating_add(age.whole_seconds()))
            .or_else(|| c.expires_datetime().map(|t| t.unix_timestamp())),
    };
    key.validate(&attrs)?;
    if attrs.secure && url.scheme() != "https" {
        return Err(CookieIssue::Insecure);
    }
    if !access.same_site && !access.navigation && attrs.same_site != Some(SameSite::None) {
        return Err(CookieIssue::CrossSite);
    }
    Ok((key, attrs))
}

impl Jar {
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            created: BTreeMap::new(),
            sequence: 0,
            capacity,
        }
    }

    pub fn purge(&mut self, time: i64) {
        self.entries.retain(|key, attrs| {
            let live = attrs.expires.is_none_or(|expiry| expiry > time);
            if !live {
                self.created.remove(key);
            }
            live
        });
    }

    pub fn put(&mut self, key: Key, value: Option<Attributes>) {
        if let Some(value) = value {
            if !self.created.contains_key(&key) {
                self.sequence = self.sequence.saturating_add(1);
                self.created.insert(key.clone(), self.sequence);
            }
            self.entries.insert(key, value);
        } else {
            self.created.remove(&key);
            self.entries.remove(&key);
        }
    }

    pub fn absorb(
        &mut self,
        url: &Url,
        headers: &HeaderMap,
        access: &Access,
        issues: &mut Vec<CookieIssue>,
    ) {
        let time = now();
        self.purge(time);
        for raw in headers.get_all(SET_COOKIE) {
            match raw
                .to_str()
                .map_err(|_| CookieIssue::Malformed)
                .and_then(|s| parse(s, url, access, time))
            {
                Err(issue) => issues.push(issue),
                Ok((key, attrs)) => {
                    if url.scheme() != "https"
                        && self.entries.iter().any(|(old, c)| {
                            c.secure
                                && old.name == key.name
                                && (domain_matches(&old.domain, &key.domain)
                                    || domain_matches(&key.domain, &old.domain))
                                && path_matches(&key.path, &old.path)
                        })
                    {
                        issues.push(CookieIssue::Insecure);
                    } else if attrs.expires.is_some_and(|expiry| expiry <= time) {
                        self.put(key, None);
                    } else if self.entries.len() >= self.capacity
                        && !self.entries.contains_key(&key)
                    {
                        issues.push(CookieIssue::Capacity);
                    } else {
                        self.put(key, Some(attrs));
                    }
                }
            }
        }
    }

    pub fn header(&mut self, url: &Url, access: &Access) -> Result<Option<HeaderValue>> {
        let time = now();
        self.purge(time);
        let mut entries = self
            .entries
            .iter()
            .filter(|(key, attrs)| key.matches(url) && attrs.eligible(url, access, time))
            .collect::<Vec<_>>();
        if entries.is_empty() {
            return Ok(None);
        }
        entries.sort_by_key(|(key, _)| (Reverse(key.path.len()), self.created.get(*key).copied()));
        let mut result = String::new();
        for (key, attrs) in entries {
            if !result.is_empty() {
                result.push_str("; ");
            }
            result.push_str(&key.name);
            result.push('=');
            result.push_str(&attrs.value);
        }
        let mut header =
            HeaderValue::from_str(&result).map_err(|_| Error::Invalid("cookie header"))?;
        header.set_sensitive(true);
        Ok(Some(header))
    }
}
