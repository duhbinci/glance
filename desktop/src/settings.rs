//! The part of the helper's settings file (`config.toml`) that the window shows. Everything else
//! in the file, comments included, stays as it is.

use std::path::PathBuf;

use toml_edit::{DocumentMut, Item, Table, value};

const DEFAULT_PORT: u16 = 47800;

/// What the Settings page shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Form {
    pub name: String,
    pub port: String,
    pub system: bool,
    pub media: bool,
    pub ai: bool,
}

fn parse(text: &str) -> Result<DocumentMut, String> {
    text.parse()
        .map_err(|_| "The settings file has an error. Open it to put it right.".to_string())
}

fn port_of(address: &str) -> Option<u16> {
    address.rsplit_once(':')?.1.parse().ok()
}

fn port(doc: &DocumentMut) -> u16 {
    doc.get("listen")
        .and_then(Item::as_array)
        .and_then(|list| list.get(0))
        .and_then(|first| port_of(first.as_str()?))
        .unwrap_or(DEFAULT_PORT)
}

fn module_on(doc: &DocumentMut, name: &str) -> bool {
    doc.get("modules")
        .and_then(|modules| modules.get(name))
        .is_some_and(|module| {
            module
                .get("enabled")
                .and_then(Item::as_bool)
                .unwrap_or(true)
        })
}

/// Where the file keeps the helper's data, if it says so.
pub fn data_dir(text: &str) -> Option<PathBuf> {
    let doc = parse(text).ok()?;
    doc.get("data_dir")
        .and_then(Item::as_str)
        .map(PathBuf::from)
}

pub fn read(text: &str) -> Result<Form, String> {
    let doc = parse(text)?;
    Ok(Form {
        name: doc
            .get("name")
            .and_then(Item::as_str)
            .unwrap_or_default()
            .to_string(),
        port: port(&doc).to_string(),
        system: module_on(&doc, "system"),
        media: module_on(&doc, "media"),
        ai: module_on(&doc, "claude_usage") || module_on(&doc, "codex_usage"),
    })
}

fn switch(doc: &mut DocumentMut, name: &str, on: bool) {
    if module_on(doc, name) == on {
        return;
    }
    let modules = doc.entry("modules").or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    let Some(modules) = modules.as_table_like_mut() else {
        return;
    };
    let module = modules
        .entry(name)
        .or_insert_with(|| Item::Table(Table::new()));
    let Some(module) = module.as_table_like_mut() else {
        return;
    };
    if on {
        module.remove("enabled");
    } else {
        module.insert("enabled", value(false));
    }
}

/// The file with the form's values in it.
pub fn apply(text: &str, form: &Form) -> Result<String, String> {
    let mut doc = parse(text)?;
    let name = form.name.trim();
    if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
        return Err("The name needs 1 to 64 characters.".to_string());
    }
    let new: u16 = form
        .port
        .trim()
        .parse()
        .ok()
        .filter(|port| *port != 0)
        .ok_or("The port must be a number from 1 to 65535.")?;
    doc["name"] = value(name);
    let old = port(&doc);
    if new != old {
        if doc.get("listen").is_none() {
            let mut list = toml_edit::Array::new();
            list.push(format!("0.0.0.0:{old}"));
            doc["listen"] = value(list);
        }
        // The addresses told to phones move with it.
        for key in ["listen", "advertise"] {
            let Some(list) = doc.get_mut(key).and_then(Item::as_array_mut) else {
                continue;
            };
            for entry in list.iter_mut() {
                if let Some(address) = entry.as_str()
                    && port_of(address) == Some(old)
                    && let Some((host, _)) = address.rsplit_once(':')
                {
                    *entry = format!("{host}:{new}").into();
                }
            }
        }
    }
    switch(&mut doc, "system", form.system);
    switch(&mut doc, "media", form.media);
    if (module_on(&doc, "claude_usage") || module_on(&doc, "codex_usage")) != form.ai {
        switch(&mut doc, "claude_usage", form.ai);
        switch(&mut doc, "codex_usage", form.ai);
        // OpenCode follows these two, unless it has a section of its own.
        if doc
            .get("modules")
            .is_some_and(|modules| modules.get("opencode_usage").is_some())
        {
            switch(&mut doc, "opencode_usage", form.ai);
        }
    }
    Ok(doc.to_string())
}

/// The settings a Linux desktop starts with; the Mac's helper writes its own.
#[cfg(any(test, not(target_os = "macos")))]
pub fn first(name: &str, data_dir: &str) -> String {
    let mut doc = DocumentMut::new();
    doc["name"] = value(name);
    doc["data_dir"] = value(data_dir);
    let mut listen = toml_edit::Array::new();
    listen.push(format!("0.0.0.0:{DEFAULT_PORT}"));
    doc["listen"] = value(listen);
    let modules = "\n[modules.system]\ndisks = [{ label = \"root\", path = \"/\" }]\n\n\
                   [modules.claude_usage]\n\n[modules.codex_usage]\n\n\
                   [modules.github]\n";
    format!("# Glance Helper settings.\n{doc}{modules}")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn changes_only_what_the_form_says() {
        let text = "# mine\nname = \"Old\" # note\nlisten = [\"0.0.0.0:47800\", \"[::]:47800\"]\n\
                    advertise = [\"192.0.2.10:47800\"]\n\n[modules.system]\ninterface = \"eth0\"\n\n\
                    [modules.docker]\nurl = \"http://127.0.0.1:2375\"\n";
        let mut form = read(text).unwrap();
        assert_eq!(form.name, "Old");
        assert_eq!(form.port, "47800");
        assert!(form.system && !form.media && !form.ai);
        assert_eq!(read(&apply(text, &form).unwrap()).unwrap(), form);

        form.name = " New ".into();
        form.port = "5000".into();
        form.system = false;
        form.ai = true;
        let new = apply(text, &form).unwrap();
        assert!(new.starts_with("# mine\n"), "{new}");
        assert!(new.contains("\"0.0.0.0:5000\", \"[::]:5000\""), "{new}");
        assert!(new.contains("\"192.0.2.10:5000\""), "{new}");
        assert!(new.contains("interface = \"eth0\""), "{new}");
        assert!(new.contains("[modules.docker]"), "{new}");
        let back = read(&new).unwrap();
        assert_eq!(back.name, "New");
        assert!(!back.system && back.ai);

        form.system = true;
        assert!(!apply(&new, &form).unwrap().contains("enabled = false"));
    }

    #[test]
    fn refuses_bad_values() {
        let text = first("Desk", "/home/me/data");
        let good = read(&text).unwrap();
        assert!(good.system && good.ai);
        assert_eq!(data_dir(&text), Some(PathBuf::from("/home/me/data")));
        for (name, port) in [
            ("", "1"),
            ("a\nb", "1"),
            ("a", "0"),
            ("a", "70000"),
            ("a", "x"),
        ] {
            let form = Form {
                name: name.into(),
                port: port.into(),
                ..good.clone()
            };
            assert!(apply(&text, &form).is_err(), "{name:?} {port}");
        }
        assert!(read("name = ").is_err());
    }
}
