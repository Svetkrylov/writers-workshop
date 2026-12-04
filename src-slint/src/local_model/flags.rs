use crate::settings::Result;
use std::collections::BTreeMap;

const MAX_FLAGS_BYTES: usize = 2048;

#[derive(Default)]
pub(super) struct LaunchFlags(BTreeMap<&'static str, Option<String>>);

impl LaunchFlags {
    pub fn parse(text: &str, cache: &str) -> Result<Self> {
        if text.len() > MAX_FLAGS_BYTES {
            return Err("Дополнительные флаги ограничены 2048 байтами.".into());
        }
        let mut flags = BTreeMap::new();
        let mut tokens = text.split_whitespace();
        while let Some(token) = tokens.next() {
            let (flag, inline) = token
                .split_once('=')
                .map_or((token, None), |(key, value)| (key, Some(value)));
            let (name, value) = match flag {
                "-t" | "--threads" => ("--threads", Some((1, 1024))),
                "-tb" | "--threads-batch" => ("--threads-batch", Some((1, 1024))),
                "-b" | "--batch-size" => ("--batch-size", Some((1, 8192))),
                "-ub" | "--ubatch-size" => ("--ubatch-size", Some((1, 8192))),
                "-ngl" | "--gpu-layers" | "--n-gpu-layers" => ("--n-gpu-layers", Some((0, 2048))),
                "-fa" | "--flash-attn" => ("--flash-attn", Some((0, 0))),
                "-lm" | "--load-mode" => ("--load-mode", Some((0, 0))),
                "-nkvo" | "--no-kv-offload" => ("--no-kv-offload", None),
                "--swa-full" => ("--swa-full", None),
                _ => return Err(format!("Флаг {flag} недоступен. Используйте параметры из справки; модель, контекст, KV-кэш и сервер задаёт профиль.").into()),
            };
            let value = match value {
                Some((min, max)) => {
                    let value = inline
                        .or_else(|| tokens.next())
                        .ok_or_else(|| format!("Укажите значение для {name}."))?;
                    let valid = match name {
                        "--flash-attn" => matches!(value, "on" | "off" | "auto"),
                        "--n-gpu-layers" if matches!(value, "auto" | "all") => true,
                        "--load-mode" => matches!(value, "auto" | "mmap" | "none"),
                        _ => value
                            .parse::<u32>()
                            .is_ok_and(|number| (min..=max).contains(&number)),
                    };
                    if !valid {
                        return Err(format!(
                            "Недопустимое значение для {name}. Проверьте справку."
                        )
                        .into());
                    }
                    Some(value.to_owned())
                }
                None if inline.is_some() => {
                    return Err(format!("Флаг {name} вводится без значения.").into())
                }
                None => None,
            };
            if flags.insert(name, value).is_some() {
                return Err(format!("Флаг {name} указан несколько раз.").into());
            }
        }
        let flags = Self(flags);
        if cache != "f16" && flags.value("--flash-attn").is_some_and(|mode| mode != "on") {
            return Err(
                "Для кванта KV-кэша Q8_0 или Q4_0 используйте --flash-attn on либо уберите флаг."
                    .into(),
            );
        }
        if flags
            .value("--ubatch-size")
            .and_then(|value| value.parse::<u32>().ok())
            .zip(
                flags
                    .value("--batch-size")
                    .and_then(|value| value.parse::<u32>().ok()),
            )
            .is_some_and(|(micro, batch)| micro > batch)
        {
            return Err(
                "Размер микропакета --ubatch-size должен быть не больше --batch-size.".into(),
            );
        }
        Ok(flags)
    }

    pub fn value(&self, name: &str) -> Option<&str> {
        self.0.get(name).and_then(Option::as_deref)
    }

    pub fn extra_args(&self) -> impl Iterator<Item = &str> {
        self.0
            .iter()
            .filter(|(name, _)| {
                !matches!(
                    **name,
                    "--n-gpu-layers"
                        | "--threads"
                        | "--threads-batch"
                        | "--batch-size"
                        | "--ubatch-size"
                        | "--load-mode"
                )
            })
            .flat_map(|(name, value)| std::iter::once(*name).chain(value.as_deref()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_known_flags_and_keeps_launch_boundaries() -> Result<()> {
        let flags = LaunchFlags::parse("-t 8\n--ubatch-size=128 -b 256 -ngl all -fa on", "q8_0")?;
        assert_eq!(flags.value("--n-gpu-layers"), Some("all"));
        assert_eq!(flags.value("--threads"), Some("8"));
        assert!(flags.extra_args().any(|arg| arg == "--flash-attn"));
        for invalid in [
            "--host 0.0.0.0",
            "-m file",
            "--threads=8 -t 4",
            "-t --port 8080",
            "-ub 512 -b 256",
            "-fa off",
            "--no-kv-offload=yes",
            "-t 4;",
            "--offline",
        ] {
            assert!(LaunchFlags::parse(invalid, "q8_0").is_err(), "{invalid}");
        }
        Ok(())
    }
}
