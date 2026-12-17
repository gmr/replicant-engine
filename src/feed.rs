//! Public web feeds (RSS and Atom). Their text is untrusted source material.
use reqwest::Url;
use roxmltree::{Document, Node};

const MAX_ITEMS: usize = 50;

#[derive(Debug, PartialEq)]
pub(crate) struct Feed {
    pub title: String,
    /// In the order of the feed, usually newest first.
    pub items: Vec<Item>,
}

#[derive(Debug, PartialEq)]
pub(crate) struct Item {
    pub key: String,
    pub title: String,
    pub link: String,
    pub summary: String,
}

pub(crate) async fn fetch(url: Url) -> Result<Feed, &'static str> {
    let accept = "application/atom+xml, application/rss+xml, application/xml;q=0.9, text/xml;q=0.9";
    let (_, (), text) = crate::reading_download::get(url, accept, |kind| {
        (kind.ends_with("xml") && kind != "application/xhtml+xml").then_some(())
    })
    .await?;
    parse(&text).ok_or("not_a_feed")
}

fn child<'a>(node: Node<'a, 'a>, name: &str) -> Option<Node<'a, 'a>> {
    node.children().find(|n| n.tag_name().name() == name)
}

/// The text of a child without markup, at most `bytes` long.
fn text(node: Node<'_, '_>, name: &str, bytes: usize) -> String {
    let Some(raw) = node
        .children()
        .find(|n| n.tag_name().name() == name)
        .map(|n| {
            n.descendants()
                .filter(Node::is_text)
                .filter_map(|n| n.text())
                .collect::<String>()
        })
    else {
        return String::new();
    };
    let words = scraper::Html::parse_fragment(&raw)
        .root_element()
        .text()
        .flat_map(str::split_whitespace)
        .collect::<Vec<_>>()
        .join(" ");
    words[..words.floor_char_boundary(bytes)].to_owned()
}

/// Drop tracking parameters. The reading tools refuse a URL with a query.
fn clean_link(link: &str) -> String {
    let Ok(mut url) = Url::parse(link.trim()) else {
        return String::new();
    };
    if url.query_pairs().all(|(name, _)| name.starts_with("utm_")) {
        url.set_query(None);
    }
    url.set_fragment(None);
    let link = url.to_string();
    if link.len() > 512 {
        String::new()
    } else {
        link
    }
}

fn parse(source: &str) -> Option<Feed> {
    // This parser refuses document type definitions, so entities cannot expand.
    let document = Document::parse(source.trim_start_matches('\u{feff}').trim_start()).ok()?;
    let root = document.root_element();
    let (head, name) = match root.tag_name().name() {
        "feed" => (root, "entry"),
        "rss" | "RDF" => (child(root, "channel")?, "item"),
        _ => return None,
    };
    let items = root
        .descendants()
        .filter(|n| n.tag_name().name() == name)
        .take(MAX_ITEMS)
        .filter_map(|item| {
            let link = item
                .children()
                .filter(|n| n.tag_name().name() == "link")
                .find(|n| n.attribute("rel").is_none_or(|rel| rel == "alternate"))
                .and_then(|n| n.attribute("href").or(n.text()))
                .map(clean_link)
                .unwrap_or_default();
            let title = text(item, "title", 200);
            let key = [text(item, "guid", 512), text(item, "id", 512)]
                .into_iter()
                .chain([link.clone(), title.clone()])
                .find(|key| !key.is_empty())?;
            let summary = [text(item, "description", 300), text(item, "summary", 300)]
                .into_iter()
                .find(|text| !text.is_empty())
                .unwrap_or_default();
            Some(Item {
                key,
                title,
                link,
                summary,
            })
        })
        .collect();
    Some(Feed {
        title: text(head, "title", 200),
        items,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "uses the network"]
    async fn a_real_feed_has_items() {
        let url = crate::openai_fetch::public_url("https://blog.rust-lang.org/feed.xml").unwrap();
        let feed = fetch(url).await.unwrap();
        assert!(!feed.items.is_empty());
        assert!(
            feed.items
                .iter()
                .all(|item| item.link.starts_with("https://"))
        );
        eprintln!("{} {:?}", feed.title, feed.items[0]);
    }

    #[test]
    fn rss_and_atom_give_plain_items() {
        let rss = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>News &amp; notes</title>
            <item><title><![CDATA[A <b>bold</b> claim]]></title><link>https://example.org/a?utm_source=rss</link>
            <guid>a-1</guid><description>&lt;p&gt;Short text.&lt;/p&gt;&lt;script&gt;</description></item>
            <item><title>No ID</title><link>https://example.org/b?id=7</link></item></channel></rss>"#;
        let feed = parse(rss).unwrap();
        assert_eq!(feed.title, "News & notes");
        assert_eq!(
            feed.items[0],
            Item {
                key: "a-1".into(),
                title: "A bold claim".into(),
                link: "https://example.org/a".into(),
                summary: "Short text.".into(),
            }
        );
        assert_eq!(feed.items[1].key, "https://example.org/b?id=7");
        let atom = r#"<feed xmlns="http://www.w3.org/2005/Atom"><title>Essays</title><entry><id>tag:1</id>
            <title>On windows</title><link rel="self" href="https://example.org/self"/>
            <link href="https://example.org/windows"/><summary>Glass.</summary></entry></feed>"#;
        let feed = parse(atom).unwrap();
        assert_eq!(feed.items[0].link, "https://example.org/windows");
        assert_eq!(feed.items[0].summary, "Glass.");
        assert_eq!(parse("<html><body/></html>"), None);
        assert_eq!(
            parse("<!DOCTYPE x [<!ENTITY a \"b\">]><rss><channel/></rss>"),
            None
        );
    }
}
