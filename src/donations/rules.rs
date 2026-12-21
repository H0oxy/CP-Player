//! Match viewer messages without converting currencies or comparing floating point values.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Rules {
    pub enabled: bool,
    pub priority: bool,
    #[serde(default)]
    pub donatex_tests: bool,
    mode: Mode,
    command: String,
    ranges: Vec<Range>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    LinkOrCommand,
    Command,
    Link,
    Message,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Range {
    currency: String,
    min: String,
    max: String,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            enabled: false,
            priority: true,
            donatex_tests: false,
            mode: Mode::LinkOrCommand,
            command: "!трек".into(),
            ranges: vec![Range {
                currency: "RUB".into(),
                min: "100".into(),
                max: String::new(),
            }],
        }
    }
}

fn units(amount: &str) -> Option<u64> {
    let (a, b) = amount.split_once('.').unwrap_or((amount, ""));
    if a.is_empty()
        || a.len() > 10
        || b.len() > 4
        || !a.bytes().chain(b.bytes()).all(|d| d.is_ascii_digit())
    {
        return None;
    }
    Some(a.parse::<u64>().ok()? * 10000 + format!("{b:0<4}").parse::<u64>().ok()?)
}

impl Rules {
    pub fn parse(input: &Value) -> Result<Self> {
        let rules: Self =
            serde_json::from_value(input.clone()).context("Проверьте правила для донатов")?;
        ensure!(
            (!rules.command.is_empty() || !matches!(rules.mode, Mode::Command))
                && rules.command.chars().count() <= 24
                && !rules
                    .command
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control()),
            "Команда должна быть одним словом до 24 символов"
        );
        ensure!(
            (1..=24).contains(&rules.ranges.len()),
            "Нужно выбрать от 1 до 24 валют"
        );
        for (i, r) in rules.ranges.iter().enumerate() {
            ensure!(
                r.currency.len() == 3 && r.currency.bytes().all(|c| c.is_ascii_uppercase()),
                "Укажите код валюты из трёх букв"
            );
            ensure!(
                !rules.ranges[..i]
                    .iter()
                    .any(|prev| prev.currency == r.currency),
                "Валюта уже есть в списке"
            );
            let low = units(&r.min).context("Проверьте нижнюю границу суммы")?;
            if !r.max.is_empty() {
                let high = units(&r.max).context("Проверьте верхнюю границу суммы")?;
                ensure!(
                    high > 0 && high >= low,
                    "Верхняя граница должна быть положительной и не меньше нижней"
                );
            }
        }
        Ok(rules)
    }

    pub fn select(&self, payment: &Payment, settings: &Value) -> Result<String> {
        let amount = units(&payment.amount)
            .filter(|n| *n > 0)
            .context("Нужна положительная сумма")?;
        let r = self
            .ranges
            .iter()
            .find(|r| r.currency == payment.currency)
            .context("Валюта не выбрана")?;
        ensure!(
            amount >= units(&r.min).unwrap()
                && (r.max.is_empty() || amount <= units(&r.max).unwrap()),
            "Сумма вне диапазона"
        );
        let text = payment.message.trim();
        let (first, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let command =
            !self.command.is_empty() && first.to_lowercase() == self.command.to_lowercase();
        let music_link = payment.link.as_deref().filter(|s| !s.is_empty());
        let query = match self.mode {
            Mode::Command | Mode::LinkOrCommand if command => rest.trim(),
            Mode::Command => anyhow::bail!("Нет команды в начале сообщения"),
            Mode::Message if command => rest.trim(),
            Mode::Message => music_link.unwrap_or(text),
            Mode::LinkOrCommand if self.command.is_empty() => music_link.unwrap_or(text),
            Mode::LinkOrCommand | Mode::Link => {
                let link = music_link.unwrap_or(first);
                ensure!(
                    looks_like_link(link),
                    "В начале сообщения нет ссылки на трек"
                );
                link
            }
        };
        ensure!(
            !query.is_empty() && query.chars().count() <= 500,
            "Нужна ссылка или название до 500 символов"
        );
        let page = crate::music::query(query, settings)?;
        if matches!(self.mode, Mode::Link)
            || matches!(self.mode, Mode::LinkOrCommand) && !command && !self.command.is_empty()
        {
            ensure!(!page.starts_with("ytsearch"), "Нужна ссылка на трек");
        }
        if let Some(reason) = crate::store::banned(settings, &serde_json::json!({"url":page})) {
            anyhow::bail!(reason);
        }
        Ok(query.to_owned())
    }
}

fn looks_like_link(link: &str) -> bool {
    let host = link
        .trim_start_matches("https://")
        .trim_start_matches("http://");
    host.split_once('/').is_some_and(|(host, path)| {
        !path.is_empty() && host.contains('.') && !link.contains(char::is_whitespace)
    })
}

pub struct Payment {
    pub donatex_test: bool,
    pub id: String,
    pub user: String,
    pub message: String,
    pub currency: String,
    pub amount: String,
    link: Option<String>,
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

impl Payment {
    pub fn read(provider: &str, data: &Value) -> Option<Self> {
        let donatex_test = provider == "donatex" && data["isTest"] == true;
        let flagged = |key: &str| {
            let v = &data[key];
            !v.is_null() && v != false && v != 0 && v != "0"
        };
        if (!donatex_test && flagged("isTest"))
            || ["test", "is_test", "isPotentiallyUnsafe", "is_replay"]
                .into_iter()
                .any(flagged)
        {
            return None;
        }
        let (user, money) = match provider {
            "donatty" => {
                // A Donatty account can also relay DonationAlerts. Only use native payments.
                if data["source"] != "DONATTY"
                    || !matches!(
                        data["moderation"]["status"].as_str(),
                        Some("NONE" | "PASSED")
                    )
                {
                    return None;
                }
                (&data["donorName"], &data["amount"])
            }
            "donationalerts" if data["name"] != "donation" => return None,
            "donatex" if !data["isTest"].is_boolean() => return None,
            _ => (&data["username"], data),
        };
        let id = scalar(&data["id"])?;
        if id.trim().is_empty() || id.len() > 128 || id == "0" {
            return None;
        }
        let name = user.as_str().unwrap_or("").trim();
        Some(Self {
            donatex_test,
            id,
            user: if name.is_empty() {
                "Аноним".into()
            } else {
                name.chars().filter(|c| !c.is_control()).take(60).collect()
            },
            message: data["message"].as_str().unwrap_or("").trim().to_owned(),
            currency: money["currency"].as_str()?.to_ascii_uppercase(),
            amount: scalar(if provider == "donatty" {
                &money["value"]
            } else {
                &money["amount"]
            })?,
            link: match provider {
                "donatex" => data["musicLink"].as_str(),
                "donatty"
                    if matches!(
                        data["media"]["moderation"]["status"].as_str(),
                        Some("PASSED" | "NONE")
                    ) =>
                {
                    data["media"]["url"].as_str()
                }
                _ => None,
            }
            .map(|s| s.trim().to_owned()),
        })
    }
}
