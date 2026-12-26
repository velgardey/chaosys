//! Local OpenAPI hints for a developer-reviewed synthetic fixture.
//! Examples are candidates, never proof of the application's business rules.
use chaosys_core::discovery;
use serde_json::Value;
use std::path::Path;

pub struct Contract(Value);

impl Contract {
    pub fn load(dir: &Path) -> Self {
        Self(discovery::openapi_document(dir).unwrap_or_default())
    }

    /// Only select inline, top-level business fields on a discovered static GET.
    /// Prefer amounts to generic success flags. Never copy arbitrary names,
    /// identifiers, strings or nested data into the plan.
    pub fn suggest(&self, route: &str) -> Option<(String, Value)> {
        self.examples(route).into_iter().next()
    }

    pub fn examples(&self, route: &str) -> Vec<(String, Value)> {
        let mut fields = Vec::new();
        if !route.starts_with('/') || route.contains(['{', '}']) {
            return fields;
        }
        let path = &self.0["paths"][route];
        let get = &path["get"];
        let response = &get["responses"]["200"];
        let media = &response["content"]["application/json"];
        let schema = &media["schema"];
        if [path, get, response, media, schema]
            .iter()
            .any(|item| item.get("$ref").is_some() || item.get("<<").is_some())
        {
            return fields;
        }
        let example = media.get("example").or_else(|| schema.get("example"));
        for key in [
            "price_cents",
            "amount_cents",
            "total_cents",
            "priceCents",
            "amountCents",
            "totalCents",
            "units",
            "in_stock",
            "inStock",
            "available",
            "paid",
            "success",
            "ok",
        ] {
            let property = &schema["properties"][key];
            if property.get("$ref").is_some()
                || property["writeOnly"] == true
                || property["format"] == "password"
            {
                continue;
            }
            // A concrete response example takes precedence over property examples.
            let value = match example {
                Some(body) => &body[key],
                None => &property["example"],
            };
            let amount = key == "units" || key.ends_with("cents") || key.ends_with("Cents");
            if (amount && value.as_u64().is_some_and(|n| n <= u32::MAX as u64))
                || (!amount && value.is_boolean())
            {
                fields.push((format!("/{key}"), value.clone()));
            }
        }
        fields
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;

    #[test]
    fn suggests_catalog_price_from_schema_property() {
        let contract = Contract::load(Path::new("../../examples/compose"));
        assert_eq!(
            contract.suggest("/catalog"),
            Some(("/price_cents".into(), json!(10000)))
        );
        assert!(contract.suggest("/orders").is_none());
    }

    #[test]
    fn prioritizes_amounts_and_excludes_secrets_and_untrusted_types() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("openapi.json");
        let suggest = |media: Value| {
            let response = json!({"content":{"application/json":media}});
            let path = json!({"get":{"responses":{"200":response}}});
            let spec = json!({"openapi":"3.1.0","paths":{"/cart":path}});
            fs::write(&file, spec.to_string()).unwrap();
            Contract::load(dir.path()).suggest("/cart")
        };
        assert_eq!(
            suggest(json!({"example":{"ok":true,"price_cents":99}})),
            Some(("/price_cents".into(), json!(99)))
        );
        assert_eq!(
            suggest(json!({"schema":{"example":{"in_stock":false}}})),
            Some(("/in_stock".into(), json!(false)))
        );
        for media in [
            json!({"example":{"token":1234,"id":1,"price_cents":"private","ok":123}}),
            json!({"schema":{"properties":{"ok":{"example":true,"writeOnly":true}}}}),
            json!({"schema":{"$ref":"file:///tmp/private","example":{"paid":true}}}),
            json!({"example":{"price_cents":-3}}),
        ] {
            assert!(suggest(media).is_none());
        }
    }

    #[test]
    fn ignores_oversize_and_symlinked_files() {
        let dir = tempfile::tempdir().unwrap();
        let spec = "openapi: 3.0.0\npaths: {}\n";
        let path = dir.path().join("openapi.yaml");
        fs::write(&path, format!("{spec}{}", " ".repeat(256 * 1024))).unwrap();
        assert!(Contract::load(dir.path()).0.is_null());
        #[cfg(unix)]
        {
            fs::write(&path, spec).unwrap();
            let child = dir.path().join("app");
            fs::create_dir(&child).unwrap();
            std::os::unix::fs::symlink(path, child.join("openapi.yaml")).unwrap();
            assert!(Contract::load(&child).0.is_null());
        }
    }
}
