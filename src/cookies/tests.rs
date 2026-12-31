use super::*;

fn url(raw: &str) -> Url {
    Url::parse(raw).unwrap()
}

fn direct(target: &Url) -> Access {
    Access::new(target, &SiteContext::Direct, &Method::GET)
}

fn receive(jar: &mut Jar, target: &Url, values: &[&str]) -> Vec<CookieIssue> {
    let mut items = HeaderMap::new();
    for raw in values {
        items.append(SET_COOKIE, HeaderValue::from_str(raw).unwrap());
    }
    let mut issues = Vec::new();
    jar.absorb(target, &items, &direct(target), &mut issues);
    issues
}

fn sent(jar: &mut Jar, to: &str) -> String {
    let target = url(to);
    jar.header(&target, &direct(&target))
        .unwrap()
        .map(|s| {
            assert!(s.is_sensitive());
            s.to_str().unwrap().to_owned()
        })
        .unwrap_or_default()
}

#[test]
fn domain_scope_default_paths_and_equal_name_order() {
    let mut jar = Jar::new(8);
    let origin = url("https://first.example.org/dir/doc");
    assert!(
        receive(
            &mut jar,
            &origin,
            &[
                "n=one; Domain=.ExAMplE.ORG; Path=/",
                "n=local; Path=relative",
                "m=near",
                "n=new; Path=/dir",
            ]
        )
        .is_empty()
    );
    assert_eq!(
        sent(&mut jar, "https://first.example.org/dir"),
        "n=new; m=near; n=one"
    );
    assert_eq!(
        sent(&mut jar, "https://first.example.org/dir/doc"),
        "n=new; m=near; n=one"
    );
    assert_eq!(sent(&mut jar, "https://first.example.org/dirty"), "n=one");
    assert_eq!(
        sent(&mut jar, "https://second.example.org/dir/doc"),
        "n=one"
    );
    assert_eq!(sent(&mut jar, "https://notexample.org/dir/doc"), "");
    assert!(receive(&mut jar, &origin, &["n=; Path=/dir; Max-Age=0"]).is_empty());
    assert_eq!(sent(&mut jar, origin.as_str()), "m=near; n=one");
}

#[test]
fn replacement_preserves_order_but_reinsertion_goes_last() {
    let origin = url("https://example.org/a");
    let mut jar = Jar::new(3);
    assert!(receive(&mut jar, &origin, &["z=1", "a=2", "b=3", "z=4"]).is_empty());
    assert_eq!(sent(&mut jar, origin.as_str()), "z=4; a=2; b=3");
    assert_eq!(
        receive(&mut jar, &origin, &["c=5"]),
        [CookieIssue::Capacity]
    );
    assert!(receive(&mut jar, &origin, &["z=; Max-Age=0", "z=6"]).is_empty());
    assert_eq!(sent(&mut jar, origin.as_str()), "a=2; b=3; z=6");
}

#[test]
fn replacing_the_first_expiry_does_not_hide_later_expirations() {
    let url = url("https://example.org/");
    let mut jar = Jar::new(4);
    for raw in ["a=1; Max-Age=1", "b=2; Max-Age=8", "a=3; Max-Age=10", "c=4"] {
        let (key, attrs) = parse(raw, &url, &direct(&url), 1000).unwrap();
        jar.put(key, Some(attrs));
    }
    jar.purge(1001);
    assert_eq!(jar.entries.len(), 3);
    let (key, attrs) = parse("d=5; Max-Age=1", &url, &direct(&url), 1001).unwrap();
    jar.put(key, Some(attrs));
    for (at, expected) in [(1002, 3), (1007, 3), (1008, 2), (1010, 1)] {
        jar.purge(at);
        assert_eq!(jar.entries.len(), expected, "at {at}");
    }
    assert_eq!(sent(&mut jar, url.as_str()), "c=4");
}

#[test]
fn public_suffix_unrelated_and_ip_domains_are_rejected() {
    for (origin, scope) in [
        ("https://q.example.co.uk", "co.uk"),
        ("https://q.example.org", "org"),
        ("https://site.github.io", "github.io"),
        ("https://a.example.org", "b.example.org"),
        ("https://notexample.org", "example.org"),
        ("https://127.0.0.1", "127.0.0.1"),
        ("https://foo.example.org", "..example.org"),
    ] {
        let mut jar = Jar::new(8);
        assert_eq!(
            receive(
                &mut jar,
                &url(origin),
                &[&format!("scope=wrong; Domain={scope}")]
            ),
            [CookieIssue::Scope],
            "{scope}"
        );
        assert!(jar.entries.is_empty());
    }
}

#[test]
fn cookie_prefix_and_secure_overlay_protection() {
    let mut jar = Jar::new(10);
    let https = url("https://sub.example.org/dir");
    let http = url("http://sub.example.org/dir");
    assert_eq!(
        receive(
            &mut jar,
            &https,
            &[
                "__Host-a=invalid; Secure",
                "__Host-b=invalid; Secure; Path=/; Domain=example.org",
                "__Secure-c=invalid",
                "__Host-Http-d=invalid; Secure; Path=/",
                "s=invalid; SameSite=None",
            ]
        ),
        [
            CookieIssue::Scope,
            CookieIssue::Scope,
            CookieIssue::Insecure,
            CookieIssue::Scope,
            CookieIssue::Insecure
        ]
    );
    assert!(
        receive(
            &mut jar,
            &https,
            &[
                "__Host-Http-d=protected; Secure; HttpOnly; Path=/",
                "session=safe; Domain=example.org; Path=/; Secure",
            ]
        )
        .is_empty()
    );
    assert_eq!(
        receive(
            &mut jar,
            &http,
            &[
                "session=shadow; Path=/dir",
                "session=; Domain=example.org; Max-Age=0"
            ]
        ),
        [CookieIssue::Insecure, CookieIssue::Insecure]
    );
    assert_eq!(sent(&mut jar, http.as_str()), "");
    assert_eq!(
        sent(&mut jar, https.as_str()),
        "__Host-Http-d=protected; session=safe"
    );
}

#[test]
fn expiry_precedence_and_saturating_overflow() {
    let target = url("https://example.org/");
    let access = direct(&target);
    for (raw, expected) in [
        (
            "t=1; Max-Age=30; Expires=Thu, 01 Jan 1970 00:00:00 GMT",
            1030,
        ),
        (
            "t=1; Expires=Sun, 06 Nov 1994 08:49:37 GMT; Max-Age=0",
            1000,
        ),
        ("t=1; Max-Age=99999999999999999999999999999", i64::MAX),
    ] {
        let (_, attrs) = parse(raw, &target, &access, 1000).unwrap();
        assert_eq!(attrs.expires, Some(expected));
        assert!(attrs.eligible(&target, &access, expected - 1));
        assert!(!attrs.eligible(&target, &access, expected));
    }
}

#[test]
fn redirect_site_chain_and_subresource_context_are_not_reset() {
    let mut jar = Jar::new(10);
    let first = url("https://first.example.org/");
    let same = url("https://two.example.org/");
    let outside = url("https://unrelated.test/");
    assert!(
        receive(
            &mut jar,
            &first,
            &[
                "s=1; Secure; Domain=example.org; SameSite=Strict",
                "l=2; Secure; Domain=example.org; SameSite=Lax",
                "n=3; Secure; Domain=example.org; SameSite=None",
            ]
        )
        .is_empty()
    );
    let mut nav = direct(&first);
    nav.redirected(&first, &same, &Method::GET);
    assert_eq!(jar.header(&same, &nav).unwrap().unwrap(), "s=1; l=2; n=3");
    nav.redirected(&same, &outside, &Method::GET);
    nav.redirected(&outside, &first, &Method::GET);
    assert_eq!(jar.header(&first, &nav).unwrap().unwrap(), "l=2; n=3");
    let sub = Access::new(
        &first,
        &SiteContext::Subresource(url("http://two.example.org/")),
        &Method::GET,
    );
    assert_eq!(jar.header(&first, &sub).unwrap().unwrap(), "n=3");
    assert_eq!(
        parse("omit=yes; SameSite=Lax", &first, &sub, now()).err(),
        Some(CookieIssue::CrossSite)
    );
    assert_eq!(
        parse("omit=yes; PaRtITioned", &first, &sub, now()).err(),
        Some(CookieIssue::Partitioned)
    );
}
