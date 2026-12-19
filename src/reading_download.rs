//! Bounded downloads of public reading material. Resolution and the connection
//! use the same checked addresses, including at each redirect.
use std::{
    net::{IpAddr, SocketAddr},
    time::Duration,
};

use reqwest::{Client, Url, header};
use scraper::{ElementRef, Html, Selector};

const DOWNLOAD_BYTES: usize = 8 * 1024 * 1024;
const MAX_REDIRECTS: usize = 4;

pub(crate) struct Download {
    pub url: Url,
    pub title: String,
    pub text: String,
}

fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !matches!(
                (a, b, c),
                (0 | 10 | 127 | 224..=255, _, _)
                    | (100, 64..=127, _)
                    | (169, 254, _)
                    | (172, 16..=31, _)
                    | (192, 0, 0 | 2)
                    | (192, 88, 99)
                    | (192, 168, _)
                    | (198, 18 | 19, _)
                    | (198, 51, 100)
                    | (203, 0, 113)
            )
        }
        IpAddr::V6(ip) => {
            let [a, b, ..] = ip.segments();
            (0x2000..0x4000).contains(&a)
                && !matches!((a, b), (0x2001, 0..=0x01ff | 0xdb8) | (0x2002 | 0x3fff, _))
        }
    }
}

pub(crate) async fn download(url: Url) -> Result<Download, &'static str> {
    let content = |kind: &str| match kind {
        "text/html" | "application/xhtml+xml" => Some(Content::Html),
        "text/plain" => Some(Content::Plain),
        "application/pdf" => Some(Content::Pdf),
        _ => None,
    };
    let accept = "text/html, text/plain;q=0.9, application/pdf;q=0.8";
    let (url, kind, content_type, bytes) = fetch(url, accept, content).await?;
    let text = match kind {
        Content::Pdf => pdf_text(bytes).await?,
        _ => decode(bytes, &content_type).ok_or("unsupported_text_encoding")?,
    };
    extract(url, kind, text)
}

/// Get public text of an accepted type, with limits on time and size.
pub(crate) async fn get<T>(
    url: Url,
    accept: &'static str,
    content: impl Fn(&str) -> Option<T>,
) -> Result<(Url, T, String), &'static str> {
    let (url, kind, content_type, bytes) = fetch(url, accept, content).await?;
    let text = decode(bytes, &content_type).ok_or("unsupported_text_encoding")?;
    Ok((url, kind, text))
}

async fn fetch<T>(
    url: Url,
    accept: &'static str,
    content: impl Fn(&str) -> Option<T>,
) -> Result<(Url, T, String, Vec<u8>), &'static str> {
    tokio::time::timeout(Duration::from_secs(20), request(url, accept, content))
        .await
        .map_err(|_| "download_timed_out")?
}

/// PDF parsing uses the CPU and can panic on a damaged file, so it runs on a
/// blocking thread. A scanned PDF has no text and gives `empty_reading_text`.
async fn pdf_text(bytes: Vec<u8>) -> Result<String, &'static str> {
    // ponytail: after the timeout the thread continues until the parser stops.
    let task = tokio::task::spawn_blocking(move || pdf_extract::extract_text_from_mem(&bytes));
    match tokio::time::timeout(Duration::from_secs(20), task).await {
        Err(_) => Err("download_timed_out"),
        Ok(Ok(Ok(text))) => Ok(text),
        Ok(_) => Err("pdf_could_not_be_read"),
    }
}

async fn request<T>(
    mut url: Url,
    accept: &'static str,
    content: impl Fn(&str) -> Option<T>,
) -> Result<(Url, T, String, Vec<u8>), &'static str> {
    for hop in 0..=MAX_REDIRECTS {
        let host = url.domain().ok_or("invalid_public_url")?;
        let addresses: Vec<SocketAddr> = tokio::net::lookup_host((host, 443))
            .await
            .map_err(|_| "source_unavailable")?
            .collect();
        if addresses.is_empty()
            || addresses
                .iter()
                .any(|address| !public_address(address.ip()))
        {
            return Err("invalid_public_address");
        }
        let client = Client::builder()
            .no_proxy()
            .https_only(true)
            .redirect(reqwest::redirect::Policy::none())
            .resolve_to_addrs(host, &addresses)
            .build()
            .map_err(|_| "source_unavailable")?;
        let mut response = client
            .get(url.clone())
            .header(header::ACCEPT, accept)
            .header(header::ACCEPT_ENCODING, "identity")
            .header(header::USER_AGENT, "replicant-engine/0.1")
            .send()
            .await
            .map_err(|_| "source_unavailable")?;
        if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            if hop == MAX_REDIRECTS {
                return Err("too_many_redirects");
            }
            let location = response
                .headers()
                .get(header::LOCATION)
                .and_then(|location| location.to_str().ok())
                .ok_or("invalid_redirect")?;
            let target = url.join(location).map_err(|_| "invalid_redirect")?;
            url = crate::openai_fetch::public_url(target.as_str()).ok_or("invalid_redirect")?;
            continue;
        }
        if !response.status().is_success() {
            return Err(failure(response.status().as_u16()));
        }
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let kind = content_type
            .split(';')
            .next()
            .and_then(|kind| content(kind.trim()))
            .ok_or("unsupported_reading_format")?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "source_unavailable")? {
            if bytes.len() + chunk.len() > DOWNLOAD_BYTES {
                return Err("source_too_large");
            }
            bytes.extend_from_slice(&chunk);
        }
        return Ok((url, kind, content_type, bytes));
    }
    Err("too_many_redirects")
}

/// A wrong address and a refusal need a different next step than a source that
/// is down, so a life must see which one it is.
fn failure(status: u16) -> &'static str {
    match status {
        404 | 410 => "page_not_found_at_this_address",
        401 | 403 | 451 => "site_refused_access",
        _ => "source_unavailable",
    }
}

/// Old pages are often Western text (ISO-8859-1 or Windows-1252) and say so.
/// Browsers read both names as Windows-1252.
fn decode(bytes: Vec<u8>, content_type: &str) -> Option<String> {
    const HIGH: &str = "€�‚ƒ„…†‡ˆ‰Š‹Œ�Ž��‘’“”•–—˜™š›œ�žŸ";
    let bytes = match String::from_utf8(bytes) {
        Ok(text) => return Some(text),
        Err(error) => error.into_bytes(),
    };
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(2048)]).to_ascii_lowercase();
    if !["iso-8859-1", "windows-1252"].iter().any(|name| {
        [content_type, &head].iter().any(|text| {
            text.split("charset=")
                .skip(1)
                .any(|rest| rest.trim_start_matches(['"', '\'']).starts_with(name))
        })
    }) {
        return None;
    }
    let high: Vec<char> = HIGH.chars().collect();
    Some(
        bytes
            .into_iter()
            .map(|byte| match byte {
                0x80..=0x9f => high[usize::from(byte - 0x80)],
                _ => char::from(byte),
            })
            .collect(),
    )
}

#[derive(Clone, Copy)]
enum Content {
    Html,
    Plain,
    Pdf,
}

fn selector(expression: &str) -> Selector {
    Selector::parse(expression).expect("static HTML selector")
}

fn text_of(element: ElementRef<'_>) -> String {
    element
        .text()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn extract(url: Url, kind: Content, text: String) -> Result<Download, &'static str> {
    let fallback = || url.host_str().unwrap_or("Public source").to_owned();
    let (title, text) = match kind {
        Content::Plain => (fallback(), text),
        // A paper usually starts with its title.
        Content::Pdf => (
            text.lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map_or_else(fallback, str::to_owned),
            text,
        ),
        Content::Html => {
            let html = Html::parse_document(&text);
            let title = ["article h1", "main h1", "title"]
                .into_iter()
                .find_map(|query| html.select(&selector(query)).next().map(text_of))
                .filter(|title| !title.is_empty())
                .unwrap_or_else(fallback);
            let scope = ["article", "main", "[role=main]", "body"]
                .into_iter()
                .find_map(|query| html.select(&selector(query)).next())
                .ok_or("empty_reading_text")?;
            let blocks = selector("h1, h2, h3, h4, p, li, pre");
            let paragraphs: Vec<String> = scope
                .select(&blocks)
                .filter(|element| {
                    !element
                        .ancestors()
                        .filter_map(ElementRef::wrap)
                        .any(|parent| {
                            matches!(
                                parent.value().name(),
                                "nav" | "aside" | "footer" | "form" | "template" | "noscript"
                            )
                        })
                        && element.select(&blocks).next().is_none()
                })
                .map(text_of)
                .filter(|paragraph| !paragraph.is_empty())
                .collect();
            (title, paragraphs.join("\n\n"))
        }
    };
    let text = text.trim().trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Err("empty_reading_text");
    }
    if text.len() > crate::continuity::MAX_WORK_BYTES {
        return Err("reading_text_too_large");
    }
    Ok(Download {
        url,
        title: title[..title.floor_char_boundary(128)].to_owned(),
        text: text.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excludes_non_public_ipv4_ipv6_and_transition_ranges() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "::1",
            "::ffff:127.0.0.1",
            "2002:7f00:1::",
            "64:ff9b::7f00:1",
            "fc00::1",
            "ff02::1",
        ] {
            assert!(!public_address(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["1.1.1.1", "2606:4700:4700::1111"] {
            assert!(public_address(ip.parse().unwrap()), "{ip}");
        }
    }

    #[test]
    fn extracts_article_text_without_navigation_or_scripts_and_bounds_unicode() {
        let url = Url::parse("https://example.org/reading").unwrap();
        let html = "<nav><p>Navigation</p></nav><article><h1>A &amp; B</h1>\
                    <p>Hello <em>little</em> book.</p><script>ignore()</script>\
                    <aside><p>An ad.</p></aside><p>End.</p></article>";
        let content = extract(url.clone(), Content::Html, html.into()).unwrap();
        assert_eq!(content.title, "A & B");
        assert_eq!(content.text, "A & B\n\nHello little book.\n\nEnd.");
        assert_eq!(
            extract(
                url,
                Content::Plain,
                "é".repeat(crate::continuity::MAX_WORK_BYTES)
            )
            .err(),
            Some("reading_text_too_large")
        );
    }

    #[tokio::test]
    async fn pdf_text_is_read_and_a_damaged_pdf_is_named() {
        let objects = [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
             /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
                .to_owned(),
            {
                let stream = "BT /F1 12 Tf 72 720 Td (Fiction and Feeling) Tj ET";
                format!(
                    "<< /Length {} >>\nstream\n{stream}\nendstream",
                    stream.len()
                )
            },
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        ];
        let mut pdf = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            offsets.push(pdf.len());
            pdf += &format!("{} 0 obj\n{object}\nendobj\n", index + 1);
        }
        let xref = pdf.len();
        pdf += &format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1);
        for offset in offsets {
            pdf += &format!("{offset:010} 00000 n \n");
        }
        pdf += &format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        );
        let text = pdf_text(pdf.into_bytes()).await.unwrap();
        let url = Url::parse("https://example.org/paper.pdf").unwrap();
        let content = extract(url, Content::Pdf, text).unwrap();
        assert_eq!(content.title, "Fiction and Feeling");
        assert_eq!(content.text, "Fiction and Feeling");
        assert_eq!(
            pdf_text(b"%PDF-1.4 damaged".to_vec()).await.err(),
            Some("pdf_could_not_be_read")
        );
    }

    #[test]
    fn a_wrong_address_is_not_an_unavailable_source() {
        assert_eq!(failure(404), "page_not_found_at_this_address");
        assert_eq!(failure(403), "site_refused_access");
        assert_eq!(failure(503), "source_unavailable");
    }

    #[test]
    fn declared_western_text_is_decoded() {
        let page = |charset: &str| {
            [
                format!("<meta charset={charset}>").as_bytes(),
                b"\x93caf\xe9\x94 \x9f",
            ]
            .concat()
        };
        let text = decode(page("\"ISO-8859-1\""), "text/html").unwrap();
        assert!(text.ends_with("“café” Ÿ"), "{text}");
        assert!(decode(page("x"), "text/html; charset=windows-1252").is_some());
        assert_eq!(decode(page("shift_jis"), "text/html"), None);
        assert_eq!(decode("é".into(), "").unwrap(), "é");
    }
}
