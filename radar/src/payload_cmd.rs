use crate::config::Settings;
use crate::{config, payload, print_json, PayloadAction};
use anyhow::{Context, Result};
use serde_json::Value;

fn read_input(input: &str) -> Result<String> {
    use std::io::Read;
    if let Some(h) = input.strip_prefix('@') {
        payload::store_get(h)
    } else if input == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s)?;
        Ok(s)
    } else {
        std::fs::read_to_string(input).with_context(|| format!("{input} okunamadı"))
    }
}

fn csv_list(v: &str) -> Vec<String> {
    v.split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn chunk_config() -> config::ChunkConfig {
    chunk_config_with_default_env().0
}

/// Ayar + profilin varsayılan Graylog ortamı.
fn chunk_config_with_default_env() -> (config::ChunkConfig, Option<String>) {
    Settings::load_optional()
        .ok()
        .flatten()
        .and_then(|s| {
            s.profiles.get(&s.active_profile).map(|p| {
                (
                    p.graylog_chunks.clone(),
                    p.graylog_default_environment.clone(),
                )
            })
        })
        .unwrap_or_default()
}

fn mask_on_for(env: Option<&str>) -> bool {
    let (cfg, default_env) = chunk_config_with_default_env();
    cfg.mask_enabled(env.or(default_env.as_deref()))
}

fn pick_payload(text: &str, which: Option<usize>) -> Result<payload::Payload> {
    let mut found = payload::extract(text);
    if found.is_empty() {
        anyhow::bail!("Metinde XML/JSON yükü bulunamadı");
    }
    let idx = which.unwrap_or(0);
    if idx >= found.len() {
        anyhow::bail!("Yük numarası {idx} yok; metinde {} yük var", found.len());
    }
    if which.is_none() && found.len() > 1 {
        eprintln!(
            "Not: metinde {} yük var, 0. yük gösteriliyor (--payload N ile seçin).",
            found.len()
        );
    }
    Ok(found.swap_remove(idx))
}

pub fn run_payload(action: PayloadAction, json: bool, env: Option<&str>) -> Result<()> {
    match action {
        PayloadAction::Outline {
            input,
            depth,
            payload: which,
            no_mask: _,
            mask_keys: _,
        } => {
            let text = read_input(&input)?;
            let all = payload::extract(&text);
            if all.is_empty() {
                anyhow::bail!("Metinde XML/JSON yükü bulunamadı");
            }
            let range: Vec<usize> = match which {
                Some(i) if i < all.len() => vec![i],
                Some(i) => anyhow::bail!("Yük numarası {i} yok; metinde {} yük var", all.len()),
                None => (0..all.len()).collect(),
            };
            for i in range {
                let p = &all[i];
                let fmt = if p.fmt == payload::Fmt::Xml {
                    "XML"
                } else {
                    "JSON"
                };
                println!(
                    "# yük {i}: {fmt}{}",
                    if p.label.is_empty() {
                        String::new()
                    } else {
                        format!(" (önek: {})", p.label)
                    }
                );
                print!("{}", payload::outline(&p.root, depth));
            }
        }
        PayloadAction::Get {
            input,
            path,
            payload: which,
            offset,
            limit,
            max_chars,
            no_mask,
            mask_keys,
        } => {
            let text = read_input(&input)?;
            let masker = masker_for(no_mask || !mask_on_for(env), mask_keys.as_deref());
            let (total, shown) =
                get_matches(&text, which, &path, offset, limit, max_chars, &masker)?;
            if json {
                let arr: Vec<Value> = shown
                    .iter()
                    .map(|(hp, v)| serde_json::json!({ "path": hp, "value": v }))
                    .collect();
                print_json(
                    &serde_json::json!({ "total": total, "offset": offset, "matches": arr }),
                )?;
            } else {
                for (hp, v) in &shown {
                    println!("== {hp}");
                    println!("{}", v.trim_end());
                }
                let next = offset + shown.len();
                if next < total {
                    println!(
                        "-- {total} eşleşmeden {next} gösterildi; devamı için --offset {next}"
                    );
                }
            }
        }
        PayloadAction::Store { input } => {
            let handle = payload::store_put(&read_input(&input)?)?;
            if json {
                print_json(&serde_json::json!({ "handle": handle }))?;
            } else {
                println!("{handle}");
            }
        }
        PayloadAction::Join {
            input,
            chunk_field,
            chunk_key,
            message_fields,
            index,
        } => {
            let raw = read_input(&input)?;
            let v: Value = serde_json::from_str(&raw).context("Girdi JSON değil")?;
            let list: Vec<Value> = if let Some(a) = v["messages"].as_array() {
                a.iter()
                    .map(|e| {
                        if e["message"].is_object() {
                            e["message"].clone()
                        } else {
                            e.clone()
                        }
                    })
                    .collect()
            } else if let Some(a) = v.as_array() {
                a.clone()
            } else {
                anyhow::bail!("Girdide `messages` dizisi yok");
            };
            let cfg = chunk_config();
            let field = chunk_field
                .or(cfg.chunk_field)
                .context("chunk alanı belirtilmedi: --chunk-field veya settings.json graylog_chunks.chunk_field")?;
            let key = chunk_key.map(|k| csv_list(&k)).unwrap_or(cfg.chunk_key);
            let msgs = message_fields
                .map(|k| csv_list(&k))
                .unwrap_or(cfg.message_fields);
            let msgs = if msgs.is_empty() {
                vec!["full_message".to_string(), "message".to_string()]
            } else {
                msgs
            };
            let joined = payload::join_chunks(&list, &field, &key, &msgs);
            if let Some(i) = index {
                let j = joined.get(i).with_context(|| {
                    format!("{i} numaralı birleşik mesaj yok ({} var)", joined.len())
                })?;
                for w in &j.warnings {
                    eprintln!("Uyarı: {w}");
                }
                print!("{}", j.text);
            } else if json {
                let arr: Vec<Value> = joined
                    .iter()
                    .enumerate()
                    .map(|(i, j)| {
                        serde_json::json!({
                            "index": i, "key": j.key, "chunks": j.chunks,
                            "chars": j.text.chars().count(), "warnings": j.warnings,
                            "payloads": payload::extract(&j.text).len(),
                        })
                    })
                    .collect();
                print_json(&Value::Array(arr))?;
            } else {
                for (i, j) in joined.iter().enumerate() {
                    println!(
                        "[{i}] anahtar={} parça={} karakter={} yük={}{}",
                        j.key,
                        j.chunks,
                        j.text.chars().count(),
                        payload::extract(&j.text).len(),
                        if j.warnings.is_empty() {
                            String::new()
                        } else {
                            format!(" ⚠ {}", j.warnings.join("; "))
                        }
                    );
                }
                println!("Metin için: --index N");
            }
        }
    }
    Ok(())
}

fn masker_for(no_mask: bool, extra: Option<&str>) -> payload::Masker {
    let cfg = chunk_config();
    let all = [
        extra.unwrap_or_default().to_string(),
        cfg.mask_keys.join(","),
    ]
    .join(",");
    payload::Masker::new(!no_mask, Some(&all))
}

/// Yol eşleşmelerini (yol, değer) olarak döner; toplam sayıyı da verir.
pub fn get_matches(
    text: &str,
    which: Option<usize>,
    path: &str,
    offset: usize,
    limit: usize,
    max_chars: usize,
    masker: &payload::Masker,
) -> Result<(usize, Vec<(String, String)>)> {
    let p = pick_payload(text, which)?;
    let hits = payload::select(&p.root, path);
    if hits.is_empty() {
        let near = payload::suggest(&p.root, path);
        if near.is_empty() {
            anyhow::bail!("`{path}` bulunamadı");
        }
        anyhow::bail!("`{path}` bulunamadı. Yakın adlar: {}", near.join(", "));
    }
    let total = hits.len();
    let out = hits
        .iter()
        .skip(offset)
        .take(limit)
        .map(|(hp, h)| {
            let name = hp.rsplit('/').next().unwrap_or("");
            let name = name.split('[').next().unwrap_or(name);
            (hp.clone(), payload::render_hit(h, name, masker, max_chars))
        })
        .collect();
    Ok((total, out))
}

fn payload_summaries(text: &str, depth: usize) -> Vec<Value> {
    payload::extract(text)
        .iter()
        .enumerate()
        .map(|(i, p)| {
            serde_json::json!({
                "index": i,
                "format": if p.fmt == payload::Fmt::Xml { "xml" } else { "json" },
                "label": p.label,
                "outline": payload::outline(&p.root, depth),
            })
        })
        .collect()
}

/// MCP: Graylog'da arar, parçaları birleştirir, mesajları yerelde saklar; AI'a tutamaç + harita döner.
pub fn fetch_payloads(
    search_result: &Value,
    chunks: &config::ChunkConfig,
    depth: usize,
    masking: bool,
) -> Result<Value> {
    let list: Vec<Value> = search_result["messages"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|e| {
                    if e["message"].is_object() {
                        e["message"].clone()
                    } else {
                        e.clone()
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let msg_fields = if chunks.message_fields.is_empty() {
        vec!["full_message".to_string(), "message".to_string()]
    } else {
        chunks.message_fields.clone()
    };
    let joined = match &chunks.chunk_field {
        Some(f) if !list.is_empty() => {
            payload::join_chunks(&list, f, &chunks.chunk_key, &msg_fields)
        }
        _ => list
            .iter()
            .enumerate()
            .map(|(i, m)| payload::JoinedMessage {
                key: i.to_string(),
                chunks: 1,
                text: msg_fields
                    .iter()
                    .filter_map(|f| m.get(f).and_then(|v| v.as_str()))
                    .find(|t| !t.is_empty())
                    .unwrap_or_default()
                    .to_string(),
                warnings: vec![],
            })
            .collect(),
    };
    let masker = masker_for(!masking, None);
    let mut out = Vec::new();
    for j in &joined {
        let handle = payload::store_put(&j.text)?;
        if !masking {
            payload::store_mark_unmasked(&handle)?;
        }
        let payloads = payload_summaries(&j.text, depth);
        let mut e = serde_json::json!({
            "handle": handle, "key": j.key, "chunks": j.chunks,
            "chars": j.text.chars().count(), "warnings": j.warnings,
            "payloads": payloads,
        });
        if payloads.is_empty() {
            let head: String = j.text.chars().take(300).collect();
            e["text_preview"] = Value::String(masker.value("", &head));
        }
        out.push(e);
    }
    Ok(serde_json::json!({
        "messages": out,
        "hint": "Alan çekmek için payload_get {handle, path}; yollar 0'dan indekslenir, `**/Ad` her derinlikte arar."
    }))
}

pub fn tool_outline(args: &Value) -> Result<Value> {
    let handle = crate::tools::req_str(args, "handle")?;
    let depth = crate::tools::opt_u32(args, "depth", 3) as usize;
    let text = payload::store_get(handle)?;
    Ok(serde_json::json!({ "payloads": payload_summaries(&text, depth) }))
}

pub fn tool_get(args: &Value) -> Result<Value> {
    let handle = crate::tools::req_str(args, "handle")?;
    let path = crate::tools::req_str(args, "path")?;
    let which = args
        .get("payload")
        .and_then(|v| v.as_u64())
        .map(|v| v as usize);
    let offset = crate::tools::opt_u32(args, "offset", 0) as usize;
    let limit = crate::tools::opt_u32(args, "limit", 20) as usize;
    let max_chars = crate::tools::opt_u32(args, "max_chars", 500) as usize;
    let masker = masker_for(payload::store_unmasked(handle), None);
    let text = payload::store_get(handle)?;
    let (total, hits) = get_matches(&text, which, path, offset, limit, max_chars, &masker)?;
    let matches: Vec<Value> = hits
        .iter()
        .map(|(p, v)| serde_json::json!({ "path": p, "value": v }))
        .collect();
    Ok(serde_json::json!({
        "total": total, "offset": offset, "matches": matches,
        "next_offset": (offset + matches.len() < total).then_some(offset + matches.len()),
    }))
}

pub fn tool_specs() -> Vec<crate::tools::McpToolSpec> {
    use serde_json::json;
    vec![
        crate::tools::McpToolSpec {
            name: "graylog_payloads",
            description: "Graylog'da arar; parçalı mesajları birleştirir (graylog_chunks ayarı), mesajı yerelde saklar ve yalnızca tutamaç (handle) + XML/JSON yapı haritası döner. İçerik için payload_get kullanın. Tam log yerine bunu tercih edin.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Graylog Lucene arama sorgusu" },
                    "graylog_environment": { "type": "string" },
                    "range": { "type": "integer", "default": 900 },
                    "limit": { "type": "integer", "default": 50 },
                    "from": { "type": "string" },
                    "to": { "type": "string" },
                    "stream_id": { "type": "string" },
                    "depth": { "type": "integer", "description": "Harita derinliği (varsayılan 3)", "default": 3 }
                },
                "required": ["query"]
            }),
        },
        crate::tools::McpToolSpec {
            name: "payload_outline",
            description: "Saklanan mesajın XML/JSON yapı haritasını verir (içerik değil yapı).",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "handle": { "type": "string" },
                    "depth": { "type": "integer", "default": 3 }
                },
                "required": ["handle"]
            }),
        },
        crate::tools::McpToolSpec {
            name: "payload_get",
            description: "Saklanan mesajdan yola göre alan çeker: `Error/Code`, `Offer[3]/Price`, `**/Code`, `Offer/@id`, `a.b[0].c`. Yolcu/kart alanları maskelenir. Uzun sonuç offset/limit ile sayfalanır; bulunamazsa yakın adlar önerilir.",
            input_schema: json!({
                "type": "object",
                "properties": {
                    "handle": { "type": "string" },
                    "path": { "type": "string" },
                    "payload": { "type": "integer", "description": "Mesajda birden çok yük varsa kaçıncısı" },
                    "offset": { "type": "integer", "default": 0 },
                    "limit": { "type": "integer", "default": 20 },
                    "max_chars": { "type": "integer", "default": 500 }
                },
                "required": ["handle", "path"]
            }),
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_stores_joins_and_get_reads_back() {
        let dir = std::env::temp_dir().join(format!("radar-pc-{}", std::process::id()));
        std::env::set_var("RADAR_PAYLOAD_DIR", &dir);
        let found = serde_json::json!({"messages":[
            {"message":{"k":"a","c":1,"m":"</Id></R>"}},
            {"message":{"k":"a","c":0,"m":"resp: <R><Pax><Surname>Doe</Surname></Pax><Id>7"}}
        ]});
        let cfg = config::ChunkConfig {
            chunk_field: Some("c".into()),
            chunk_key: vec!["k".into()],
            message_fields: vec!["m".into()],
            mask_keys: vec![],
            ..Default::default()
        };
        let r = fetch_payloads(&found, &cfg, 3, true).unwrap();
        let m = &r["messages"][0];
        assert_eq!(m["chunks"], 2);
        assert!(m["payloads"][0]["outline"]
            .as_str()
            .unwrap()
            .contains("Pax"));
        let h = m["handle"].as_str().unwrap();
        let g = tool_get(&serde_json::json!({"handle": h, "path": "**/Surname"})).unwrap();
        assert_eq!(g["matches"][0]["value"], "***");
        let id = tool_get(&serde_json::json!({"handle": h, "path": "Id"})).unwrap();
        assert_eq!(id["matches"][0]["value"], "7");
    }

    #[test]
    fn masking_can_be_turned_off_per_environment() {
        let dir = std::env::temp_dir().join(format!("radar-pm-{}", std::process::id()));
        std::env::set_var("RADAR_PAYLOAD_DIR", &dir);
        let mut cfg = config::ChunkConfig::default();
        assert!(cfg.mask_enabled(Some("prod")));
        cfg.mask_environments.insert("test".into(), false);
        assert!(cfg.mask_enabled(Some("prod")));
        assert!(!cfg.mask_enabled(Some("test")));
        cfg.mask = Some(false);
        assert!(!cfg.mask_enabled(None));
        cfg.mask_environments.insert("prod".into(), true);
        assert!(cfg.mask_enabled(Some("prod")));

        let found = serde_json::json!({"messages":[
            {"message":{"message":"<R><Pax><Surname>Doe</Surname></Pax></R>"}}
        ]});
        let get = |handle: &str| {
            tool_get(&serde_json::json!({"handle": handle, "path": "**/Surname"})).unwrap()
                ["matches"][0]["value"]
                .clone()
        };
        let off = fetch_payloads(&found, &config::ChunkConfig::default(), 3, false).unwrap();
        assert_eq!(get(off["messages"][0]["handle"].as_str().unwrap()), "Doe");
        let on = fetch_payloads(&found, &config::ChunkConfig::default(), 3, true).unwrap();
        assert_eq!(get(on["messages"][0]["handle"].as_str().unwrap()), "***");
    }
}
