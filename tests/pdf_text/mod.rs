use flate2::{Compression, write::ZlibEncoder};
use std::{
    io::Write,
    process::{Command, Stdio},
};

/// A one-page PDF. `content` is the page's content stream and `filter` its
/// stream dictionary entries.
fn pdf(content: &[u8], filter: &str) -> Vec<u8> {
    let objects: [Vec<u8>; 5] = [
        b"<< /Type /Catalog /Pages 2 0 R >>".to_vec(),
        b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec(),
        b"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
          /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>"
            .to_vec(),
        [
            format!("<< /Length {}{filter} >>\nstream\n", content.len()).as_bytes(),
            content,
            b"\nendstream",
        ]
        .concat(),
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_vec(),
    ];
    let mut file = b"%PDF-1.4\n".to_vec();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(file.len());
        file.extend(format!("{} 0 obj\n", index + 1).as_bytes());
        file.extend(object);
        file.extend(b"\nendobj\n");
    }
    let xref = file.len();
    file.extend(b"xref\n0 6\n0000000000 65535 f \n");
    for offset in offsets {
        file.extend(format!("{offset:010} 00000 n \n").as_bytes());
    }
    file.extend(
        format!("trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes(),
    );
    file
}

fn pdf_text(file: &[u8]) -> (bool, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_replicant-engine"))
        .args(["pdf-text", &(16 * 1024 * 1024).to_string()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(file).unwrap();
    let output = child.wait_with_output().unwrap();
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).trim().to_owned(),
    )
}

#[test]
fn a_pdf_is_read_and_a_decompression_bomb_stops_at_the_heap_limit() {
    let page = b"BT /F1 12 Tf 72 720 Td (Fiction and Feeling) Tj ET";
    assert_eq!(
        pdf_text(&pdf(page, "")),
        (true, "Fiction and Feeling".into())
    );

    // 256 MiB of spaces is a valid content stream and compresses to about 256 KiB.
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::best());
    let spaces = vec![b' '; 1024 * 1024];
    for _ in 0..256 {
        encoder.write_all(&spaces).unwrap();
    }
    let bomb = encoder.finish().unwrap();
    assert!(bomb.len() < 1024 * 1024);
    assert_eq!(
        pdf_text(&pdf(&bomb, " /Filter /FlateDecode")),
        (false, String::new())
    );
    assert!(!pdf_text(b"%PDF-1.4 damaged").0);
}
