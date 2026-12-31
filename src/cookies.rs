use crate::{Bytes, Error, HeaderMap, HeaderValue, Method, Result, Url};
use cookie::{Cookie, SameSite};
use http::header::SET_COOKIE;
use indexmap::IndexMap;
#[cfg(test)]
mod tests;
use std::{
    cmp::Reverse,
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

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct Key {
    pub name: Box<str>,
    pub domain: Box<str>,
    pub path: Box<str>,
    pub host_only: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Attributes {
    pub value: Box<str>,
    pub secure: bool,
    pub http_only: bool,
    pub same_site: Option<SameSite>,
    pub expires: Option<i64>,
}

#[cfg(feature = "browser")]
pub(crate) type Entries = std::collections::BTreeMap<Key, Attributes>;

pub(crate) struct Jar {
    pub entries: IndexMap<Key, Attributes>,
    // Replacing or deleting the earliest expiry can cause an early sweep,
    // but a new cookie can never postpone a sweep past its own expiry.
    next_expiry: i64,
    pub capacity: usize,
}

pub(crate) struct Access {
    same_site: bool,
    navigation: bool,
    safe: bool,
}

fn site(url: &Url) -> (&str, &str) {
    let host = url.host_str().unwrap_or_default();
    let domain = if url.domain().is_some() {
        psl::domain_str(host).unwrap_or(host)
    } else {
        host
    };
    (url.scheme(), domain)
}

impl Access {
    pub(crate) fn new(url: &Url, context: &SiteContext, method: &Method) -> Self {
        let same_site = match context {
            SiteContext::Direct => true,
            SiteContext::Navigation(from) | SiteContext::Subresource(from) => {
                site(from) == site(url)
            }
        };
        Self {
            same_site,
            navigation: !matches!(context, SiteContext::Subresource(_)),
            safe: method.is_safe(),
        }
    }

    pub(crate) fn redirected(&mut self, from: &Url, to: &Url, method: &Method) {
        // Once the chain crosses sites, even a return to the original site
        // remains cross-site. No owned copy of the initiating URL is needed.
        self.same_site = self.same_site && site(from) == site(to);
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
        || (host
            .strip_suffix(domain)
            .is_some_and(|prefix| prefix.ends_with('.'))
            && host.parse::<IpAddr>().is_err())
}

fn name_prefix(name: &str, prefix: &str) -> bool {
    name.get(..prefix.len())
        .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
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
            .is_some_and(|host| host != self.domain.as_ref() && domain_matches(host, &self.domain))
            && path_matches(url.path(), &self.path)
    }

    #[cfg(feature = "browser")]
    pub(crate) fn matches(&self, url: &Url) -> bool {
        url.host_str()
            .is_some_and(|host| self.matches_scope(host, url.path()))
    }

    fn matches_scope(&self, host: &str, path: &str) -> bool {
        (host == self.domain.as_ref() || (!self.host_only && domain_matches(host, &self.domain)))
            && path_matches(path, &self.path)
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
                    || !matches!(url::Host::parse(&self.domain),Ok(url::Host::Domain(ref d)) if d==self.domain.as_ref())
                    || self
                        .domain
                        .split('.')
                        .any(|part| part.is_empty() || part.len() > 63)))
        {
            return Err(CookieIssue::Scope);
        }
        let host = name_prefix(&self.name, "__Host-");
        let http = name_prefix(&self.name, "__Http-");
        if (name_prefix(&self.name, "__Secure-")
            || host
            || http
            || attrs.same_site == Some(SameSite::None))
            && !attrs.secure
        {
            return Err(CookieIssue::Insecure);
        }
        if host && (!self.host_only || self.path.as_ref() != "/")
            || (http || name_prefix(&self.name, "__Host-Http-")) && !attrs.http_only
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
            parsed.into_boxed_str()
        }
    };
    if name_prefix(c.name(), "__Host-") && c.path() != Some("/") {
        return Err(CookieIssue::Scope);
    }
    let key = Key {
        name: c.name().into(),
        domain,
        path: c
            .path()
            .filter(|p| p.starts_with('/'))
            .unwrap_or_else(|| default_path(url))
            .into(),
        host_only: c.domain().is_none(),
    };
    let attrs = Attributes {
        value: c.value().into(),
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
            entries: IndexMap::new(),
            next_expiry: i64::MAX,
            capacity,
        }
    }

    pub fn purge(&mut self, time: i64) {
        if time < self.next_expiry {
            return;
        }
        self.next_expiry = i64::MAX;
        self.entries.retain(|_, attrs| match attrs.expires {
            Some(expiry) if expiry <= time => false,
            Some(expiry) => {
                self.next_expiry = self.next_expiry.min(expiry);
                true
            }
            None => true,
        });
    }

    pub fn put(&mut self, key: Key, value: Option<Attributes>) {
        if let Some(value) = value {
            if let Some(expiry) = value.expires {
                self.next_expiry = self.next_expiry.min(expiry);
            }
            // Replacement keeps the original position.
            self.entries.insert(key, value);
        } else {
            self.entries.shift_remove(&key);
        }
    }

    #[cfg(feature = "browser")]
    pub fn snapshot(&self, url: &Url) -> Entries {
        self.entries
            .iter()
            .filter(|(key, _)| key.matches(url))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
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
        if self.entries.is_empty() {
            return Ok(None);
        }
        let time = now();
        self.purge(time);
        let Some(host) = url.host_str() else {
            return Ok(None);
        };
        let path = url.path();
        let mut entries = self
            .entries
            .iter()
            .filter(|(key, attrs)| {
                key.matches_scope(host, path) && attrs.eligible(url, access, time)
            })
            .collect::<Vec<_>>();
        if entries.is_empty() {
            return Ok(None);
        }
        // Stable path order preserves insertion order among ties.
        entries.sort_by_key(|(key, _)| Reverse(key.path.len()));
        let size = entries
            .iter()
            .map(|(key, attrs)| key.name.len() + attrs.value.len() + 3)
            .sum::<usize>();
        let mut result = String::with_capacity(size - 2);
        for (key, attrs) in entries {
            if !result.is_empty() {
                result.push_str("; ");
            }
            result.push_str(&key.name);
            result.push('=');
            result.push_str(&attrs.value);
        }
        let mut header = HeaderValue::from_maybe_shared(Bytes::from(result))
            .map_err(|_| Error::Invalid("cookie header"))?;
        header.set_sensitive(true);
        Ok(Some(header))
    }
}
