use crate::config::Settings;
use crate::{config, payload, print_json, PayloadAction};
use anyhow::{Context, Result};
use serde_json::Value;

fn read_input(input: &str) -> Result<String> {
    use std::io::Read;
    if input == "-" {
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
    Settings::load_optional()
        .ok()
        .flatten()
        .and_then(|s| {
            s.profiles
                .get(&s.active_profile)
                .map(|p| p.graylog_chunks.clone())
        })
        .unwrap_or_default()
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

pub fn run_payload(action: PayloadAction, json: bool) -> Result<()> {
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
            let cfg = chunk_config();
            let extra = [mask_keys.unwrap_or_default(), cfg.mask_keys.join(",")].join(",");
            let masker = payload::Masker::new(!no_mask, Some(&extra));
            let p = pick_payload(&text, which)?;
            let hits = payload::select(&p.root, &path);
            if hits.is_empty() {
                let near = payload::suggest(&p.root, &path);
                if near.is_empty() {
                    anyhow::bail!("`{path}` bulunamadı");
                }
                anyhow::bail!("`{path}` bulunamadı. Yakın adlar: {}", near.join(", "));
            }
            let total = hits.len();
            let shown: Vec<_> = hits.iter().skip(offset).take(limit).collect();
            if json {
                let arr: Vec<Value> = shown
                    .iter()
                    .map(|(hp, h)| {
                        let name = hp.rsplit('/').next().unwrap_or("");
                        serde_json::json!({ "path": hp, "value": payload::render_hit(h, name, &masker, max_chars) })
                    })
                    .collect();
                print_json(
                    &serde_json::json!({ "total": total, "offset": offset, "matches": arr }),
                )?;
            } else {
                for (hp, h) in &shown {
                    let name = hp.rsplit('/').next().unwrap_or("");
                    let name = name.split('[').next().unwrap_or(name);
                    println!("== {hp}");
                    println!(
                        "{}",
                        payload::render_hit(h, name, &masker, max_chars).trim_end()
                    );
                }
                let next = offset + shown.len();
                if next < total {
                    println!(
                        "-- {total} eşleşmeden {next} gösterildi; devamı için --offset {next}"
                    );
                }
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
