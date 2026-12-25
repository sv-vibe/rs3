//! Drawings that somebody else made. GPUI's own renderer opens every file a drawing names, on this
//! computer or, on Windows, on any other. No option of it turns that off, so it never sees the names.
use std::sync::{Arc, LazyLock};
use usvg::{FontResolver, ImageHrefResolver, Options, Tree, WriteOptions, fontdb::Database};

static CLOSED: LazyLock<Options<'static>> = LazyLock::new(|| {
    let mut fonts = Database::new();
    fonts.load_font_data(include_bytes!("../fonts/Inter-Regular.ttf").to_vec());
    Options {
        image_href_resolver: ImageHrefResolver { resolve_data: ImageHrefResolver::default_data_resolver(), resolve_string: Box::new(|_, _| None) },
        // Text without any font would be dropped. It is written back as text, and GPUI finds its font.
        font_resolver: FontResolver { select_font: Box::new(|_, fonts| fonts.faces().next().map(|face| face.id)), select_fallback: Box::new(|_, _, _| None) },
        fontdb: Arc::new(fonts),
        ..Default::default()
    }
});

/// The same drawing without the files it names. Images it holds itself stay. `None` if it is no drawing.
pub fn without_files(bytes: Vec<u8>) -> Option<Vec<u8>> {
    // Only an `image` or a `feImage` names a file, and only an entity could spell one differently.
    let plain = std::str::from_utf8(&bytes).is_ok_and(|text| !text.contains("mage") && !text.contains("<!ENTITY"));
    if plain {
        return Some(bytes);
    }
    let tree = Tree::from_data(&bytes, &CLOSED).ok()?;
    Some(tree.to_string(&WriteOptions { preserve_text: true, ..Default::default() }).into_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::SvgRenderer;

    /// Whether the middle of the drawing is red, as GPUI draws it.
    fn is_red(svg: Vec<u8>) -> bool {
        let image = SvgRenderer::new(Arc::new(())).render_single_frame(&svg, 1.).unwrap();
        let (bytes, width) = (image.as_bytes(0).unwrap(), image.size(0).width.0 as usize);
        let at = (bytes.len() / 4 / width / 2 * width + width / 2) * 4;
        // Blue comes first.
        bytes[at + 2] > 200 && bytes[at] < 50
    }

    #[test]
    fn a_drawing_opens_no_file_it_names() {
        let folder = std::env::temp_dir().join(format!("rs3-svg-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("red.svg");
        let red = r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="#ff0000"/></svg>"##;
        std::fs::write(&file, red).unwrap();
        let path = file.display();
        let image = format!(r#"<image href="{path}" width="40" height="40"/>"#);
        let whole = |head: &str, body: &str| format!(r#"{head}<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="40" height="40">{body}</svg>"#).into_bytes();
        let nested = format!("data:image/svg+xml;utf8,{}", String::from_utf8(whole("", &image)).unwrap().replace('<', "%3C").replace('>', "%3E").replace('"', "%22").replace('#', "%23"));
        let named = [
            whole("", &image),
            whole("", &image.replace("href", "xlink:href")),
            whole("", &format!(r##"<filter id="f" x="0" y="0" width="1" height="1"><feImage href="{path}"/></filter><rect width="40" height="40" filter="url(#f)"/>"##)),
            whole(&format!("<!DOCTYPE svg [<!ENTITY i '<image xmlns=\"http://www.w3.org/2000/svg\" href=\"{path}\" width=\"40\" height=\"40\"/>'>]>"), "&i;"),
            whole(&format!("<!DOCTYPE svg [<!ENTITY p '{path}'>]>"), r#"<image href="&p;" width="40" height="40"/>"#),
            whole("", &format!(r#"<image href="{nested}" width="40" height="40"/>"#)),
        ];
        // The first shows that GPUI does open files when nothing stands before it.
        assert!(is_red(named[0].clone()));
        for svg in named {
            assert!(!is_red(without_files(svg.clone()).unwrap()), "{}", String::from_utf8_lossy(&svg));
        }
        // What it holds itself is still drawn.
        let own = red.replace('<', "%3C").replace('>', "%3E").replace('"', "%22").replace('#', "%23");
        assert!(is_red(without_files(whole("", &format!(r#"<image href="data:image/svg+xml;utf8,{own}" width="40" height="40"/>"#))).unwrap()));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_rewritten_drawing_keeps_its_words() {
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="40"><text x="4" y="20" font-family="serif" font-size="14">Größe 漢字</text><image href="x.png"/></svg>"#;
        let kept = String::from_utf8(without_files(svg.into()).unwrap()).unwrap();
        assert!(kept.contains("Größe 漢字") && kept.contains("serif") && !kept.contains("x.png"), "{kept}");
    }
}
