//! Advanced Query Builder over the existing unified query model (doc §55).

use serde::{Deserialize, Serialize};

use crate::filters::MetaFilter;

/// Supported builder fields. Name is the ordinary unified text query, while
/// metadata fields reuse `MetaFilter::to_filters` rather than a second query
/// engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Field {
    Name,
    Type,
    Modified,
    Path,
    ExcludePath,
    Size,
}

impl Field {
    pub const ALL: [Field; 6] = [
        Field::Name,
        Field::Type,
        Field::Modified,
        Field::Path,
        Field::ExcludePath,
        Field::Size,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Name => "名称",
            Self::Type => "类型",
            Self::Modified => "修改时间",
            Self::Path => "路径",
            Self::ExcludePath => "排除路径",
            Self::Size => "大小",
        }
    }

    pub const fn hint(self) -> &'static str {
        match self {
            Self::Name => "包含关键词",
            Self::Type => "pdf, docx",
            Self::Modified => "30（天）",
            Self::Path => "D:\\项目\\报告",
            Self::ExcludePath => "D:\\项目\\临时",
            Self::Size => "10（MB）",
        }
    }
}

/// One enabled or disabled Builder row. Disabled rows remain visible but are
/// excluded from the unified query state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Condition {
    pub field: Field,
    pub value: String,
    pub enabled: bool,
}

impl Condition {
    pub fn new(field: Field) -> Self {
        Self {
            field,
            value: String::new(),
            enabled: true,
        }
    }

    pub fn set_value(&mut self, value: String) {
        let mut value = value;
        while value.len() > ps_ipc::messages::MAX_QUERY_LEN {
            value.pop();
        }
        self.value = value;
    }
}

/// Flat AND Builder (the backend filter contract is AND across metadata
/// lanes; extension values are OR within the type lane). This is a bounded
/// GUI draft, not a persistent second query format.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Builder {
    pub conditions: Vec<Condition>,
    pub errors: Vec<String>,
}

impl Builder {
    /// Returns a bounded copy safe to persist: at most one row per field,
    /// each value capped exactly like live Builder input, and transient
    /// validation errors dropped.
    pub fn bounded(&self) -> Self {
        let mut bounded = Self::default();
        for condition in &self.conditions {
            if bounded
                .conditions
                .iter()
                .any(|existing| existing.field == condition.field)
            {
                continue;
            }
            let value = condition
                .value
                .chars()
                .take(ps_ipc::messages::MAX_QUERY_LEN)
                .collect::<String>();
            bounded.conditions.push(Condition {
                field: condition.field,
                value,
                enabled: condition.enabled,
            });
        }
        bounded
    }

    /// Adds a field row once; repeated Add activates/focuses the same lane.
    pub fn ensure(&mut self, field: Field) -> &mut Condition {
        if let Some(index) = self
            .conditions
            .iter()
            .position(|condition| condition.field == field)
        {
            self.conditions[index].enabled = true;
            &mut self.conditions[index]
        } else {
            self.conditions.push(Condition::new(field));
            self.conditions
                .last_mut()
                .expect("just-pushed condition exists")
        }
    }

    /// Live chip labels for enabled non-empty drafts. Applying remains
    /// explicit so typing never starts a query before the user asks.
    pub fn chips(&self) -> Vec<String> {
        self.conditions
            .iter()
            .filter(|condition| condition.enabled && !condition.value.trim().is_empty())
            .map(|condition| format!("{}: {}", condition.field.label(), condition.value.trim()))
            .collect()
    }

    /// Writes supported conditions into the single query model. The returned
    /// text is the name lane only; callers combine it with the user's own
    /// query draft so Builder never replaces unrelated words.
    pub fn commit(&mut self, query: &str, now_ms: i64) -> (String, MetaFilter) {
        let mut filter = MetaFilter::default();
        let mut name_terms: Vec<String> = query.split_whitespace().map(str::to_owned).collect();
        self.errors.clear();
        for condition in self.conditions.iter().filter(|c| c.enabled) {
            let value = condition.value.trim();
            if value.is_empty() {
                continue;
            }
            match condition.field {
                Field::Name => {
                    name_terms.extend(value.split_whitespace().map(str::to_owned));
                }
                Field::Type => {
                    filter.extension = value
                        .split(',')
                        .map(str::trim)
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join(",")
                        .to_ascii_lowercase();
                }
                Field::Modified => match value.parse::<u32>() {
                    Ok(days) if days > 0 => {
                        filter.time = crate::filters::TimePreset::Custom;
                        filter.time_end_ms = Some(now_ms);
                        filter.time_start_ms = now_ms.checked_sub(i64::from(days) * 86_400_000);
                        if filter.time_start_ms.is_none() {
                            filter.time = crate::filters::TimePreset::All;
                            filter.time_end_ms = None;
                            self.errors.push("修改时间超出范围".to_owned());
                        }
                    }
                    _ => self.errors.push("修改时间天数无效".to_owned()),
                },
                Field::Path => filter.path_prefix = Some(value.to_owned()),
                Field::ExcludePath => filter.path_exclude = Some(value.to_owned()),
                Field::Size => match value.parse::<u64>() {
                    Ok(mb) if mb > 0 => match mb.checked_mul(1024 * 1024) {
                        Some(size_min) => filter.size_min = Some(size_min),
                        None => self.errors.push("大小 MB 超出范围".to_owned()),
                    },
                    Ok(_) => self.errors.push("大小 MB 必须大于 0".to_owned()),
                    Err(_) => self.errors.push("大小 MB 无效".to_owned()),
                },
            }
        }
        filter = filter.bounded();
        let mut text = name_terms.join(" ");
        while text.len() > ps_ipc::messages::MAX_QUERY_LEN {
            text.pop();
        }
        (text, filter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_persistence_keeps_one_value_per_field_and_drops_errors() {
        let long_value = "a".repeat(ps_ipc::messages::MAX_QUERY_LEN + 1);
        let mut builder = Builder::default();
        builder.errors.push("stale".to_owned());
        builder.conditions = vec![
            Condition {
                field: Field::Name,
                value: long_value,
                enabled: false,
            },
            Condition {
                field: Field::Name,
                value: "duplicate".to_owned(),
                enabled: true,
            },
            Condition {
                field: Field::Path,
                value: "D:/reports".to_owned(),
                enabled: true,
            },
        ];
        let bounded = builder.bounded();
        assert_eq!(bounded.conditions.len(), 2);
        assert_eq!(bounded.conditions[0].field, Field::Name);
        assert!(!bounded.conditions[0].enabled);
        assert_eq!(
            bounded.conditions[0].value.chars().count(),
            ps_ipc::messages::MAX_QUERY_LEN
        );
        assert_eq!(bounded.conditions[1].value, "D:/reports");
        assert!(bounded.errors.is_empty());
    }

    #[test]
    fn empty_builder_keeps_query_and_default_filter() {
        let mut builder = Builder::default();
        let (query, filter) = builder.commit("report", 1);
        assert_eq!(query, "report");
        assert_eq!(filter, MetaFilter::default());
        assert!(builder.errors.is_empty());
    }

    #[test]
    fn supported_rows_map_to_unified_filter_semantics() {
        let mut builder = Builder::default();
        builder.ensure(Field::Name).value = "fraud".to_owned();
        builder.ensure(Field::Type).value = "PDF".to_owned();
        builder.ensure(Field::Path).value = "D:/Work".to_owned();
        builder.ensure(Field::Size).value = "10".to_owned();
        builder.ensure(Field::Modified).value = "30".to_owned();
        builder.ensure(Field::ExcludePath).value = "D:/Work/archive".to_owned();
        let (query, filter) = builder.commit("report", 1_700_000_000_000);
        assert_eq!(query, "report fraud");
        assert_eq!(filter.extension, "pdf");
        assert_eq!(filter.path_prefix.as_deref(), Some("D:/Work"));
        assert_eq!(filter.path_exclude.as_deref(), Some("D:/Work/archive"));
        assert_eq!(filter.size_min, Some(10 * 1024 * 1024));
        assert_eq!(filter.time, crate::filters::TimePreset::Custom);
        assert_eq!(
            filter.time_start_ms,
            Some(1_700_000_000_000 - 2_592_000_000)
        );
        assert_eq!(filter.time_end_ms, Some(1_700_000_000_000));
    }

    #[test]
    fn condition_values_are_bounded() {
        let mut builder = Builder::default();
        let condition = builder.ensure(Field::Name);
        condition.set_value("界".repeat(ps_ipc::messages::MAX_QUERY_LEN + 8));
        assert!(condition.value.len() <= ps_ipc::messages::MAX_QUERY_LEN);
        assert!(condition.value.ends_with('界'));
        assert!(condition.value.ends_with('界'));
    }

    #[test]
    fn chips_show_enabled_non_empty_rows_live() {
        let mut builder = Builder::default();
        builder.ensure(Field::Name).value = " report ".to_owned();
        builder.ensure(Field::Size).value = "0".to_owned();
        builder.ensure(Field::Path).value = "D:/Work".to_owned();
        builder.conditions[2].enabled = false;
        assert_eq!(builder.chips(), ["名称: report", "大小: 0"]);
    }

    #[test]
    fn disabled_and_empty_rows_are_excluded() {
        let mut builder = Builder::default();
        builder.ensure(Field::Type).value = "pdf".to_owned();
        builder.ensure(Field::Path).value = "D:/Work".to_owned();
        builder.conditions[0].enabled = false;
        builder.conditions[1].value.clear();
        let (query, filter) = builder.commit("q", 0);
        assert_eq!(query, "q");
        assert!(!filter.is_active());
    }

    #[test]
    fn invalid_numeric_rows_do_not_poison_valid_lanes() {
        let mut builder = Builder::default();
        builder.ensure(Field::Modified).value = "not-a-day".to_owned();
        builder.ensure(Field::Size).value = "10".to_owned();
        let (_, filter) = builder.commit("", 1);
        assert_eq!(filter.size_min, Some(10 * 1024 * 1024));
        assert!(filter.is_active());
    }

    #[test]
    fn zero_and_overflowing_size_rows_are_rejected() {
        let mut builder = Builder::default();
        builder.ensure(Field::Size).value = "0".to_owned();
        let (_, filter) = builder.commit("", 1);
        assert_eq!(filter, MetaFilter::default());
        assert_eq!(builder.errors, ["大小 MB 必须大于 0"]);

        builder.conditions[0].value = "18446744073709551616".to_owned();
        let (_, filter) = builder.commit("", 1);
        assert_eq!(filter, MetaFilter::default());
        assert_eq!(builder.errors, ["大小 MB 无效"]);

        builder.conditions[0].value = "17592186044416".to_owned();
        let (_, filter) = builder.commit("", 1);
        assert_eq!(filter, MetaFilter::default());
        assert_eq!(builder.errors, ["大小 MB 超出范围"]);
    }
}
