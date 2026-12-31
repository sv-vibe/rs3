use super::{palette, table::{Control, SETTINGS, UNREAD, Where}};
use rs3_core::settings::contract;

/// The table is typed by hand, and the contract is generated from the web app.
#[test]
fn every_setting_is_one_the_contract_knows() {
    for setting in SETTINGS.iter().filter(|setting| !["theme", "themes", "reducedMotion", "trustedSites"].contains(&setting.key)) {
        let key = setting.key;
        let (known, is_project) = (contract().server.get(key).is_some() || contract().project_file.contains_key(key), contract().project.iter().any(|known| known == key));
        match setting.place {
            Where::Device => assert!(contract().client.get(key).is_some(), "{key} is no device setting"),
            Where::Environment => assert!(known && !is_project, "{key} is not an environment's own"),
            Where::Project => assert!(is_project, "{key} is not for projects"),
        }
        if let Control::Choice(options) = setting.control {
            let default = rs3_core::settings::scoped::pick(contract().default(key), setting.fields);
            assert!(default.is_null() || options.iter().any(|(option, _)| default.as_str() == *option), "{key} does not offer its default {default}");
        }
    }
    assert!(UNREAD.iter().all(|key| SETTINGS.iter().any(|setting| setting.key == *key)));
}

#[test]
fn theme_colors_read_as_in_a_browser() {
    let near = |text: &str, hex: u32| {
        let (read, wanted) = (gpui_kit::Rgba::from(palette::color(text).unwrap()), gpui_kit::rgb(hex));
        [(read.r, wanted.r), (read.g, wanted.g), (read.b, wanted.b)].iter().all(|(a, b)| (a - b).abs() < 0.006)
    };
    // As culori, which the web app uses, computes them.
    assert!(near("oklch(0.72 0.17 330)", 0xde79d7) && near("oklch(72% 0.17 330deg)", 0xde79d7));
    assert!(near("oklch(1 0 0)", 0xffffff) && near("#1c1220", 0x1c1220) && near("rgb(28 18 32)", 0x1c1220));
    assert!(palette::color("plum()").is_none() && palette::color("#12").is_none());
}
