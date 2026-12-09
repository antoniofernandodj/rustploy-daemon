//! Os nomes `Docker*` de antes de a seção virar **Runtime**: clientes já instalados e agentes
//! continuam funcionando. O comando antigo é aceito (`serde(alias)` no `Command`) e quem o usa
//! recebe a resposta com o nome antigo; o SSE só manda os nomes novos para quem pede
//! `names=runtime`.

use serde_json::Value;

/// (nome atual, nome antigo) dos comandos e das respostas.
const NAMES: [(&str, &str); 8] = [
    ("RuntimeImages", "DockerImages"),
    ("RuntimeVolumes", "DockerVolumes"),
    ("RuntimeNetworks", "DockerNetworks"),
    ("RuntimeContainers", "DockerContainers"),
    ("RuntimeCleanupConfig", "DockerCleanupConfig"),
    ("RuntimeCleanupConfigGet", "DockerCleanupConfigGet"),
    ("RuntimeCleanupConfigSet", "DockerCleanupConfigSet"),
    ("RuntimeCleanupRunNow", "DockerCleanupRunNow"),
];

/// Chaves do snapshot e dos eventos do SSE.
const SSE_KEYS: [(&str, &str); 5] = [
    ("\"runtime_images\":", "\"docker_images\":"),
    ("\"runtime_volumes\":", "\"docker_volumes\":"),
    ("\"runtime_networks\":", "\"docker_networks\":"),
    ("\"runtime_containers\":", "\"docker_containers\":"),
    (
        "\"RuntimeCleanupCompleted\":",
        "\"DockerCleanupCompleted\":",
    ),
];

/// O comando (em JSON) veio com um nome antigo?
pub fn is_legacy_command(command: &Value) -> bool {
    let name = match command {
        Value::String(name) => Some(name.as_str()),
        Value::Object(map) => map.keys().next().map(String::as_str),
        _ => None,
    };
    name.is_some_and(|name| NAMES.iter().any(|(_, old)| *old == name))
}

/// Devolve a resposta com o nome antigo; `Ok`, `Err` e o resto passam como estão.
pub fn legacy_response(response: Value) -> Value {
    match response {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, value)| {
                    let old = NAMES.iter().find(|(new, _)| *new == key);
                    (old.map_or(key, |(_, old)| old.to_string()), value)
                })
                .collect(),
        ),
        other => other,
    }
}

/// Um quadro do SSE com as chaves antigas. Uma aspa dentro de um texto JSON vem escapada, então
/// só nomes de campo casam.
pub fn legacy_sse(frame: &str) -> String {
    SSE_KEYS
        .iter()
        .fold(frame.to_string(), |text, (new, old)| text.replace(new, old))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::protocol::Command;

    #[test]
    fn old_commands_still_parse_and_are_recognised() {
        for (new, old) in NAMES {
            if new == "RuntimeCleanupConfig" {
                continue;
            }
            let (legacy, current) = if new == "RuntimeCleanupConfigSet" {
                let config = crate::domain::RuntimeCleanupConfig::default();
                (
                    json!({ old: { "config": config } }),
                    json!({ new: { "config": config } }),
                )
            } else {
                (json!(old), json!(new))
            };
            assert!(is_legacy_command(&legacy), "{old}");
            assert!(!is_legacy_command(&current), "{new}");
            let parsed: Command = serde_json::from_value(legacy).unwrap();
            assert_eq!(serde_json::to_value(parsed).unwrap(), current);
        }
    }

    #[test]
    fn responses_and_sse_frames_go_back_to_the_old_names() {
        assert_eq!(
            legacy_response(json!({ "RuntimeImages": [] })),
            json!({ "DockerImages": [] })
        );
        assert_eq!(legacy_response(json!({ "Err": 1 })), json!({ "Err": 1 }));
        assert_eq!(
            legacy_sse(r#"{"runtime_images":[],"log":"\\"runtime_images\\":"}"#),
            r#"{"docker_images":[],"log":"\\"runtime_images\\":"}"#
        );
    }
}
