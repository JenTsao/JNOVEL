use serde_json::{Map, Value};

pub type JsonMap = Map<String, Value>;

/// Collects the root JSON object plus common nested container objects (`data`, `book_info`,
/// `bookInfo`, `book_data`, `meta`, `props`) for tolerant metadata extraction.
pub fn collect_maps(raw: &Value) -> Vec<&JsonMap> {
    let mut maps = Vec::new();
    if let Some(map) = raw.as_object() {
        maps.push(map);
        for key in [
            "book_info",
            "bookInfo",
            "book_data",
            "data",
            "meta",
            "props",
        ] {
            if let Some(child) = map.get(key).and_then(Value::as_object) {
                maps.push(child);
            }
        }
    }
    maps
}

/// Extracts the first non-empty string representation across candidate keys,
/// tolerating integers and finite floats (some APIs mix string/number IDs).
pub fn pick_string(map: &JsonMap, keys: &[&str]) -> Option<String> {
    for key in keys {
        let Some(val) = map.get(*key) else {
            continue;
        };
        if let Some(s) = value_to_string_lossy(val) {
            return Some(s);
        }
    }
    None
}

pub fn value_to_string_lossy(val: &Value) -> Option<String> {
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

pub fn pick_u64(map: &JsonMap, keys: &[&str]) -> Option<u64> {
    for key in keys {
        let Some(val) = map.get(*key) else {
            continue;
        };
        if let Some(n) = val.as_u64() {
            return Some(n);
        }
        if let Some(n) = val.as_i64()
            && n >= 0
        {
            return Some(n as u64);
        }
        if let Some(s) = val.as_str()
            && let Ok(n) = s.trim().parse::<u64>()
        {
            return Some(n);
        }
    }
    None
}

pub fn pick_i64(map: &JsonMap, keys: &[&str]) -> Option<i64> {
    for key in keys {
        let Some(val) = map.get(*key) else {
            continue;
        };
        if let Some(n) = val.as_i64() {
            return Some(n);
        }
        if let Some(s) = val.as_str()
            && let Ok(n) = s.trim().parse::<i64>()
        {
            return Some(n);
        }
    }
    None
}

pub fn pick_tags(map: &JsonMap) -> Vec<String> {
    for key in ["tags", "book_tags", "tag", "category", "categories"] {
        let Some(val) = map.get(key) else {
            continue;
        };
        match val {
            Value::Array(arr) => {
                let items: Vec<String> = arr
                    .iter()
                    .filter_map(|v| {
                        v.as_str()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(ToString::to_string)
                    })
                    .collect();
                if !items.is_empty() {
                    return items;
                }
            }
            Value::String(s) => {
                let items: Vec<String> = s
                    .split([',', '，', '/', '、', '|'])
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(ToString::to_string)
                    .collect();
                if !items.is_empty() {
                    return items;
                }
            }
            _ => {}
        }
    }
    Vec::new()
}

pub fn pick_cover(map: &JsonMap) -> Option<String> {
    pick_string(
        map,
        &[
            "cover",
            "cover_url",
            "pic_url",
            "thumb_url",
            "thumbUrl",
            "thumbUri",
            "thumb",
            "image_link",
            "image",
            "coverUrl",
            "book_cover",
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn picks_mixed_string_and_number_fields_tolerantly() {
        let v = json!({
            "data": {
                "book_id": 7123456,
                "chapter_sort": "42",
                "tags": "玄幻，热血/爽文",
                "cover_url": "https://img.example.com/c.jpg"
            }
        });
        let maps = collect_maps(&v);
        assert!(maps.len() >= 2);
        assert_eq!(
            pick_string(maps[1], &["book_id"]).as_deref(),
            Some("7123456")
        );
        assert_eq!(pick_u64(maps[1], &["chapter_sort"]), Some(42));
        assert_eq!(pick_tags(maps[1]), vec!["玄幻", "热血", "爽文"]);
        assert_eq!(
            pick_cover(maps[1]).as_deref(),
            Some("https://img.example.com/c.jpg")
        );
    }
}
