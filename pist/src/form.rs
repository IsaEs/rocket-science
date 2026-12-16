//! Ayarlar ekranının form görünümü: pist.toml ile JSON arasında gidip gelir.
//! Formdan dönerken dosya baştan yazılmaz; değişmeyen satırlar ve yorumlar korunur.

use crate::config::err;
use serde_json::Value as Json;
use std::io;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value};

/// Dosyadaki değerler, JSON olarak.
pub fn values(content: &str) -> io::Result<Json> {
    let value: toml::Value = toml::from_str(content).map_err(|e| err(format!("pist.toml: {e}")))?;
    serde_json::to_value(value).map_err(|e| err(e.to_string()))
}

/// Formdaki değerleri dosyaya işler: JSON'da olmayan anahtar silinir, değişmeyen dokunulmaz.
pub fn apply(content: &str, values: &Json) -> io::Result<String> {
    let mut doc: DocumentMut = content
        .parse()
        .map_err(|e| err(format!("pist.toml: {e}")))?;
    let object = values
        .as_object()
        .ok_or_else(|| err("ayarlar bir nesne olmalı"))?;
    sync_table(doc.as_table_mut(), object, 0)?;
    Ok(doc.to_string())
}

fn sync_table(
    table: &mut Table,
    values: &serde_json::Map<String, Json>,
    depth: usize,
) -> io::Result<()> {
    let gone: Vec<String> = table
        .iter()
        .map(|(k, _)| k.to_string())
        .filter(|k| !values.contains_key(k) || values[k].is_null())
        .collect();
    for key in gone {
        table.remove(&key);
    }
    for (key, value) in values {
        if value.is_null() {
            continue;
        }
        match (table.get_mut(key), value) {
            (Some(Item::Table(inner)), Json::Object(map)) => sync_table(inner, map, depth + 1)?,
            (Some(Item::Value(Value::InlineTable(inner))), Json::Object(map)) => {
                sync_inline(inner, map)?
            }
            (Some(Item::Value(existing)), _) if !value.is_object() => {
                let next = scalar(value)?;
                if !same(existing, &next) {
                    let decor = existing.decor().clone();
                    *existing = next;
                    *existing.decor_mut() = decor;
                }
            }
            (_, Json::Object(map)) => {
                // Bölümler ve servisler [tablo], daha derini (env) satır içi tablo olur.
                if depth <= 1 {
                    let mut inner = Table::new();
                    inner.set_implicit(depth == 0 && map.values().all(Json::is_object));
                    sync_table(&mut inner, map, depth + 1)?;
                    table.insert(key, Item::Table(inner));
                } else {
                    let mut inner = InlineTable::new();
                    sync_inline(&mut inner, map)?;
                    table.insert(key, Item::Value(Value::InlineTable(inner)));
                }
            }
            _ => {
                table.insert(key, Item::Value(scalar(value)?));
            }
        }
    }
    Ok(())
}

fn sync_inline(table: &mut InlineTable, values: &serde_json::Map<String, Json>) -> io::Result<()> {
    let gone: Vec<String> = table
        .iter()
        .map(|(k, _)| k.to_string())
        .filter(|k| !values.contains_key(k) || values[k].is_null())
        .collect();
    for key in gone {
        table.remove(&key);
    }
    for (key, value) in values {
        if value.is_null() {
            continue;
        }
        let next = scalar(value)?;
        match table.get_mut(key) {
            Some(existing) if same(existing, &next) => {}
            Some(existing) => {
                let decor = existing.decor().clone();
                *existing = next;
                *existing.decor_mut() = decor;
            }
            None => {
                table.insert(key, next);
            }
        }
    }
    Ok(())
}

fn same(a: &Value, b: &Value) -> bool {
    let mut a = a.clone();
    a.decor_mut().clear();
    let mut b = b.clone();
    b.decor_mut().clear();
    a.to_string().trim() == b.to_string().trim()
}

fn scalar(value: &Json) -> io::Result<Value> {
    Ok(match value {
        Json::String(s) => s.as_str().into(),
        Json::Bool(b) => (*b).into(),
        Json::Number(n) => match n.as_i64() {
            Some(i) => i.into(),
            None => n.as_f64().unwrap_or_default().into(),
        },
        Json::Array(items) => {
            let mut array = Array::new();
            for item in items {
                array.push(scalar(item)?);
            }
            Value::Array(array)
        }
        Json::Object(map) => {
            let mut inline = InlineTable::new();
            sync_inline(&mut inline, map)?;
            Value::InlineTable(inline)
        }
        Json::Null => return Err(err("boş değer")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FILE: &str = r#"# başlık yorumu
workspace = "C:/work"   # yorum kalır
nexus = "eski"

[services.shop]
port = 8081
env = { A = "1" }

[services.cart]
port = 8082
"#;

    #[test]
    fn keeps_comments_and_untouched_lines() {
        let mut v = values(FILE).unwrap();
        assert_eq!(v["services"]["shop"]["port"], 8081);
        v["services"]["shop"]["port"] = json!(9000);
        v["services"]["shop"]["env"]["B"] = json!("2");
        v["services"]["cart"]
            .as_object_mut()
            .unwrap()
            .insert("build".into(), json!("mvn package"));
        v["services"]["new"] = json!({ "port": 7000, "env": { "X": "y" } });
        v["worktree"] = json!({ "base": "origin/develop" });
        v["services"].as_object_mut().unwrap().remove("cart");
        let out = apply(FILE, &v).unwrap();
        assert!(out.contains("# başlık yorumu"));
        assert!(out.contains("workspace = \"C:/work\"   # yorum kalır"));
        assert!(out.contains("nexus = \"eski\""));
        assert!(out.contains("port = 9000"));
        assert!(out.contains("B = \"2\""));
        assert!(!out.contains("[services.cart]"));
        assert!(out.contains("[services.new]"));
        assert!(out.contains("env = { X = \"y\" }"));
        assert!(out.contains("[worktree]"));
        // Sonuç pist ayarı olarak geçerli.
        let parsed = crate::config::Config::parse(&out).unwrap();
        assert_eq!(parsed.services["new"].port, 7000);
        assert_eq!(apply(FILE, &values(FILE).unwrap()).unwrap(), FILE);
    }
}
