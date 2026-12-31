//! Celsius or Fahrenheit. Everything is read, compared and kept in Celsius, limits of rules and curves too: only the
//! words change.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Scale {
    #[default]
    Celsius,
    Fahrenheit,
}

impl Scale {
    /// The number to show for this many degrees Celsius.
    pub fn of(self, celsius: f64) -> f64 {
        match self {
            Scale::Celsius => celsius,
            Scale::Fahrenheit => celsius * 9.0 / 5.0 + 32.0,
        }
    }

    /// "91°"
    pub fn short(self, celsius: f64) -> String {
        format!("{:.0}°", self.of(celsius))
    }

    /// "91 °C"
    pub fn long(self, celsius: f64) -> String {
        format!("{:.0} {}", self.of(celsius), self.symbol())
    }

    pub fn symbol(self) -> &'static str {
        match self {
            Scale::Celsius => "°C",
            Scale::Fahrenheit => "°F",
        }
    }

    /// The name `--degrees` takes and the settings file keeps.
    pub fn key(self) -> &'static str {
        match self {
            Scale::Celsius => "celsius",
            Scale::Fahrenheit => "fahrenheit",
        }
    }

    pub fn parse(key: &str) -> Option<Scale> {
        [Scale::Celsius, Scale::Fahrenheit].into_iter().find(|scale| scale.key() == key)
    }

    /// A sentence that somebody else wrote in Celsius, such as "reached 91 °C". Every number right before a "°" is
    /// turned over, and what already says Fahrenheit stays.
    pub fn rewrite(self, text: &str) -> String {
        if self == Scale::Celsius {
            return text.into();
        }
        let mut all = String::new();
        let mut rest = text;
        while let Some((before, after)) = rest.split_once('°') {
            let number = before.strip_suffix(' ').unwrap_or(before);
            let head = number.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
            // A minus counts only where it can't be the dash of a range, as in "20-90°".
            let start = match head.strip_suffix('-') {
                Some(sign) if sign.is_empty() || sign.ends_with([' ', '(']) => sign.len(),
                _ => head.len(),
            };
            let celsius = number[start..].parse::<f64>().ok().filter(|_| !after.starts_with('F'));
            rest = after;
            match celsius {
                Some(celsius) => {
                    all.push_str(&before[..start]);
                    all.push_str(&format!("{:.0}", self.of(celsius)));
                    all.push_str(&before[number.len()..]);
                    all.push('°');
                    if let Some(after) = after.strip_prefix('C') {
                        all.push('F');
                        rest = after;
                    }
                }
                None => {
                    all.push_str(before);
                    all.push('°');
                }
            }
        }
        all.push_str(rest);
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_temperature_in_both() {
        let (c, f) = (Scale::Celsius, Scale::Fahrenheit);
        assert_eq!((c.short(48.0), f.short(48.0)), ("48°".into(), "118°".into()));
        assert_eq!((c.long(100.0), f.long(100.0)), ("100 °C".into(), "212 °F".into()));
        assert_eq!(Scale::parse(f.key()), Some(f));
        assert_eq!(Scale::parse("kelvin"), None);
    }

    #[test]
    fn sentences_of_others_are_turned_over() {
        for (celsius, fahrenheit) in [
            ("Processor reached 91 °C", "Processor reached 196 °F"),
            ("91°", "196°"),
            ("stays over 85.5 °C for 5 minutes", "stays over 186 °F for 5 minutes"),
            ("20% up to 20°, 100% from 100°", "20% up to 68°, 100% from 212°"),
            ("It is -5 °C (-10°).", "It is 23 °F (14°)."),
            ("from 20-90 °C", "from 20-194 °F"),
            ("Already 70 °F, turned by 90° or in °C", "Already 70 °F, turned by 194° or in °C"),
            ("°", "°"),
            ("no temperature", "no temperature"),
        ] {
            assert_eq!(Scale::Fahrenheit.rewrite(celsius), fahrenheit, "{celsius}");
            assert_eq!(Scale::Celsius.rewrite(celsius), celsius);
        }
    }
}
