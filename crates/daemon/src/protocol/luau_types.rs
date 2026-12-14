//! Os tipos Luau da API (`rustploy-gui/views/scripts/types/protocol.luau`), gerados do
//! esquema JSON (schemars) de `Command`, `Response` e `Event` e de tudo o que eles
//! alcançam em `domain`. Só existe com a feature `schema`:
//!
//! ```sh
//! # regrava o arquivo da GUI (no agregador)
//! RUSTPLOY_WRITE_LUAU_TYPES=1 cargo test --features schema luau_types
//! # confere: falha se o arquivo da GUI estiver velho
//! cargo test --features schema luau_types
//! ```
//!
//! Tradução: struct → tabela com os campos (o que o serde pode omitir, `T?`); enum
//! só de unidades → união de textos; enum com dados (forma externa do serde) →
//! união de `{ Variante: T }` e textos; `Option<T>` → `T?`; mapa → `{ [string]: T }`;
//! data → `string`; esquema aberto → `unknown`.

use schemars::schema::{InstanceType, RootSchema, Schema, SchemaObject, SingleOrVec};
use std::collections::BTreeMap;
use std::fmt::Write;

/// O arquivo Luau inteiro, determinístico (definições em ordem alfabética).
pub fn generate() -> String {
    let settings = schemars::r#gen::SchemaSettings::draft07().with(|s| {
        s.option_nullable = false;
        s.option_add_null_type = true;
    });
    let roots: Vec<(&str, RootSchema)> = vec![
        (
            "Command",
            settings
                .clone()
                .into_generator()
                .into_root_schema_for::<super::Command>(),
        ),
        (
            "Response",
            settings
                .clone()
                .into_generator()
                .into_root_schema_for::<super::Response>(),
        ),
        (
            "Event",
            settings
                .clone()
                .into_generator()
                .into_root_schema_for::<super::Event>(),
        ),
        // Fora de `protocol`, mas no snapshot (seções `dashboard` e `containers` de
        // cada serviço): a GUI monta o tipo `Snapshot` com eles.
        (
            "DashboardProject",
            settings
                .clone()
                .into_generator()
                .into_root_schema_for::<crate::api::http::dashboard::DashboardProject>(),
        ),
        (
            "ManagedContainer",
            settings
                .into_generator()
                .into_root_schema_for::<crate::engine::containers::ManagedContainer>(),
        ),
    ];
    let mut definitions: BTreeMap<String, Schema> = BTreeMap::new();
    for (name, root) in &roots {
        for (k, v) in &root.definitions {
            definitions.insert(k.clone(), v.clone());
        }
        definitions.insert((*name).to_string(), Schema::Object(root.schema.clone()));
    }
    let mut out = String::new();
    out.push_str(
        "--!strict\n\
         -- GERADO pelo daemon (src/protocol/luau_types.rs) a partir do esquema de\n\
         -- `Command`, `Response` e `Event`. Não edite à mão: regrave com\n\
         -- `make luau-types` no agregador. O teste do daemon falha se este arquivo\n\
         -- ficar atrás dos tipos do Rust.\n\n",
    );
    for (name, schema) in &definitions {
        // O lado da escrita (`Command`) e a `Response` inteira ficam como união
        // estrita: comando com nome ou campo errado é erro de tipo.
        let strict = name == "Command" || name == "Response";
        STRICT_UNION.with(|c| c.set(strict));
        let body = luau_of(schema, 0);
        STRICT_UNION.with(|c| c.set(false));
        let _ = writeln!(out, "export type {} = {}\n", type_name(name), body);
    }
    if let Some(Schema::Object(response)) = definitions.get("Response") {
        out.push_str(&response_fields(response));
    }
    out.push_str("return nil\n");
    out
}

thread_local! {
    /// Gerando o topo do `Command`/`Response`: a união fica estrita.
    static STRICT_UNION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Um enum do serde na forma externa (`{ Git = … }`, `"Unidade"`) como o lado da
/// leitura o usa: as variantes com dados numa tabela só, cada uma opcional
/// (`{ Git: GitSource?, Compose: …? }`), mais os textos das variantes sem dados. O
/// solver de tipos do Luau não acessa `.Git` numa união de tabelas; nesta forma,
/// `source.Git` tem o tipo certo. `None` se o `oneOf` não é um enum assim.
fn tagged_fields(list: &[Schema], level: usize) -> Option<String> {
    let mut units: Vec<String> = Vec::new();
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    for member in list {
        let Schema::Object(object) = member else {
            return None;
        };
        if let Some(values) = &object.enum_values {
            for v in values {
                match v {
                    serde_json::Value::String(name) => units.push(format!("{name:?}")),
                    _ => return None,
                }
            }
            continue;
        }
        let validation = object.object.as_ref()?;
        if validation.properties.len() != 1 || validation.required.len() != 1 {
            return None;
        }
        let (name, schema) = validation.properties.iter().next()?;
        if !validation.required.contains(name) {
            return None;
        }
        fields.insert(name.clone(), luau_of(schema, level + 1));
    }
    if fields.is_empty() {
        return None;
    }
    let mut table = String::from("{\n");
    for (name, ty) in &fields {
        let ty = if ty.contains(" | ") || ty.contains('\n') {
            format!("({ty})?")
        } else if ty.ends_with('?') {
            ty.clone()
        } else {
            format!("{ty}?")
        };
        let _ = writeln!(table, "{}{name}: {ty},", indent(level + 1));
    }
    table.push_str(&indent(level));
    table.push('}');
    units.push(table);
    Some(units.join(" | "))
}

/// `ResponseFields`: a `Response` como UMA tabela, cada variante um campo opcional
/// (`Projects: { Project }?`; a variante sem dados, `Ok: boolean?`). O solver de
/// tipos do Luau não estreita a união de ~150 formas por campo; esta forma deixa
/// `response.Projects` ter o tipo certo. O `api:fetch` da GUI entrega a resposta
/// nela (a variante sem dados vira `{ Ok = true }`).
fn response_fields(response: &SchemaObject) -> String {
    let mut fields: BTreeMap<String, String> = BTreeMap::new();
    let variants = response
        .subschemas
        .as_ref()
        .and_then(|s| s.one_of.as_ref().or(s.any_of.as_ref()))
        .cloned()
        .unwrap_or_default();
    for variant in &variants {
        let Schema::Object(object) = variant else {
            continue;
        };
        if let Some(values) = &object.enum_values {
            for v in values {
                if let serde_json::Value::String(name) = v {
                    fields.insert(name.clone(), "boolean".to_string());
                }
            }
            continue;
        }
        if let Some(validation) = &object.object {
            for (name, schema) in &validation.properties {
                fields.insert(name.clone(), luau_of(schema, 1));
            }
        }
    }
    let mut out = String::from(
        "-- A `Response` como uma tabela só, cada variante um campo opcional (ver\n\
         -- `api:fetch`).\nexport type ResponseFields = {\n",
    );
    for (name, ty) in &fields {
        let ty = if ty.contains(" | ") || ty.contains('\n') {
            format!("({ty})?")
        } else if ty.ends_with('?') {
            ty.clone()
        } else {
            format!("{ty}?")
        };
        let _ = writeln!(out, "    {name}: {ty},");
    }
    out.push_str("}\n\n");
    out
}

/// O nome do `$ref` (`#/definitions/ServiceSpec`) como nome de tipo Luau.
fn type_name(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name);
    base.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn indent(level: usize) -> String {
    "    ".repeat(level)
}

fn luau_of(schema: &Schema, level: usize) -> String {
    match schema {
        Schema::Bool(true) => "unknown".to_string(),
        Schema::Bool(false) => "never".to_string(),
        Schema::Object(object) => luau_of_object(object, level),
    }
}

/// Uma união, sem repetir e com `T?` quando um dos lados é `nil`.
fn union(parts: Vec<String>) -> String {
    let mut seen: Vec<String> = Vec::new();
    let mut nullable = false;
    for p in parts {
        if p == "nil" {
            nullable = true;
        } else if !seen.contains(&p) {
            seen.push(p);
        }
    }
    let body = match seen.len() {
        0 => return "nil".to_string(),
        1 => seen.remove(0),
        _ => seen.join(" | "),
    };
    if nullable {
        if body.contains(" | ") || body.contains('\n') {
            format!("({body})?")
        } else {
            format!("{body}?")
        }
    } else {
        body
    }
}

fn luau_of_object(object: &SchemaObject, level: usize) -> String {
    if let Some(reference) = &object.reference {
        return type_name(reference);
    }
    if let Some(values) = &object.enum_values {
        let parts = values
            .iter()
            .map(|v| match v {
                serde_json::Value::String(s) => format!("{s:?}"),
                serde_json::Value::Null => "nil".to_string(),
                serde_json::Value::Bool(_) => "boolean".to_string(),
                serde_json::Value::Number(_) => "number".to_string(),
                _ => "unknown".to_string(),
            })
            .collect();
        return union(parts);
    }
    if let Some(sub) = &object.subschemas {
        let list = sub
            .one_of
            .as_ref()
            .or(sub.any_of.as_ref())
            .or(sub.all_of.as_ref().filter(|a| a.len() == 1));
        if let Some(list) = list {
            if !STRICT_UNION.with(|c| c.get())
                && let Some(fields) = tagged_fields(list, level)
            {
                return fields;
            }
            let parts = list.iter().map(|s| luau_of(s, level)).collect();
            return union(parts);
        }
        if let Some(all) = &sub.all_of {
            let parts: Vec<String> = all.iter().map(|s| luau_of(s, level)).collect();
            return parts.join(" & ");
        }
    }
    let types: Vec<InstanceType> = match &object.instance_type {
        Some(SingleOrVec::Single(t)) => vec![**t],
        Some(SingleOrVec::Vec(v)) => v.clone(),
        None => {
            if object.object.is_some() {
                vec![InstanceType::Object]
            } else {
                return "unknown".to_string();
            }
        }
    };
    let parts = types
        .iter()
        .map(|t| match t {
            InstanceType::Null => "nil".to_string(),
            InstanceType::Boolean => "boolean".to_string(),
            InstanceType::Integer | InstanceType::Number => "number".to_string(),
            InstanceType::String => "string".to_string(),
            InstanceType::Array => {
                let item = object
                    .array
                    .as_ref()
                    .and_then(|a| a.items.as_ref())
                    .map(|items| match items {
                        SingleOrVec::Single(s) => luau_of(s, level),
                        SingleOrVec::Vec(v) => union(v.iter().map(|s| luau_of(s, level)).collect()),
                    })
                    .unwrap_or_else(|| "unknown".to_string());
                format!("{{ {item} }}")
            }
            InstanceType::Object => luau_table(object, level),
        })
        .collect();
    union(parts)
}

/// Uma tabela: os campos declarados, ou `{ [string]: T }` para um mapa.
fn luau_table(object: &SchemaObject, level: usize) -> String {
    let Some(validation) = &object.object else {
        return "{ [string]: unknown }".to_string();
    };
    if validation.properties.is_empty() {
        let value = validation
            .additional_properties
            .as_ref()
            .map(|s| luau_of(s, level))
            .unwrap_or_else(|| "unknown".to_string());
        return format!("{{ [string]: {value} }}");
    }
    let mut out = String::from("{\n");
    for (field, schema) in &validation.properties {
        let mut ty = luau_of(schema, level + 1);
        let optional = !validation.required.contains(field);
        if optional && !ty.ends_with('?') {
            ty = if ty.contains(" | ") || ty.contains('\n') {
                format!("({ty})?")
            } else {
                format!("{ty}?")
            };
        }
        let key = if field.chars().all(|c| c.is_alphanumeric() || c == '_')
            && !field.starts_with(|c: char| c.is_ascii_digit())
        {
            field.clone()
        } else {
            format!("[{field:?}]")
        };
        let _ = writeln!(out, "{}{key}: {ty},", indent(level + 1));
    }
    out.push_str(&indent(level));
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    /// O arquivo da GUI, quando o daemon está dentro do agregador.
    fn gui_file() -> std::path::PathBuf {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../rustploy-gui/views/scripts/types/protocol.luau")
    }

    #[test]
    fn luau_types_are_fresh() {
        let text = super::generate();
        let path = gui_file();
        if std::env::var_os("RUSTPLOY_WRITE_LUAU_TYPES").is_some() {
            std::fs::create_dir_all(path.parent().expect("pasta")).expect("criar a pasta");
            std::fs::write(&path, &text).expect("gravar protocol.luau");
            return;
        }
        let Ok(current) = std::fs::read_to_string(&path) else {
            // Fora do agregador não há GUI para conferir.
            return;
        };
        assert!(
            current == text,
            "{} está atrás dos tipos do Rust: rode `make luau-types` no agregador",
            path.display()
        );
    }

    #[test]
    fn service_spec_and_command_are_usable() {
        let text = super::generate();
        assert!(
            text.contains("export type ServiceSpec = {"),
            "sem ServiceSpec"
        );
        assert!(text.contains("export type Command ="), "sem Command");
        assert!(text.contains("Ping"), "variante de unidade do Command some");
    }
}
