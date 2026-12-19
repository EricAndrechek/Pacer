//! Values read without trust. Claude Code's lines are not a stable contract: a
//! field can change its type in any release, and that must cost the one field,
//! not the request on the same line.

use std::borrow::Cow;
use std::fmt;
use std::marker::PhantomData;

use serde::de::value::MapAccessDeserializer;
use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

/// The methods of a visitor for the kinds of value it does not want: each is read
/// past and counts as `$instead`.
macro_rules! instead {
    ($instead:expr; $($kind:ident)+) => { $(instead!(@$kind $instead);)+ };
    (@null $instead:expr) => {
        fn visit_unit<E>(self) -> Result<Self::Value, E> { Ok($instead) }
    };
    (@flag $instead:expr) => {
        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> { Ok($instead) }
    };
    (@number $instead:expr) => {
        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> { Ok($instead) }
        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> { Ok($instead) }
        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> { Ok($instead) }
    };
    (@text $instead:expr) => {
        fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> { Ok($instead) }
    };
    (@list $instead:expr) => {
        fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Self::Value, A::Error> {
            while list.next_element::<IgnoredAny>()?.is_some() {}
            Ok($instead)
        }
    };
    (@object $instead:expr) => {
        fn visit_map<A: MapAccess<'de>>(self, mut object: A) -> Result<Self::Value, A::Error> {
            while object.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            Ok($instead)
        }
    };
}

macro_rules! expecting {
    ($what:literal) => {
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str($what)
        }
    };
}

/// A text, or nothing when the field holds anything else.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Text<'a>(Option<Cow<'a, str>>);

impl Text<'_> {
    /// `None` for an empty one too: an id or a name that is empty says nothing.
    pub fn get(&self) -> Option<&str> {
        self.0.as_deref().filter(|text| !text.is_empty())
    }

    pub fn owned(&self) -> Option<String> {
        self.get().map(str::to_owned)
    }

    /// Present, even if empty.
    pub fn is_given(&self) -> bool {
        self.0.is_some()
    }
}

impl<'de: 'a, 'a> Deserialize<'de> for Text<'a> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Wanted;
        impl<'de> Visitor<'de> for Wanted {
            type Value = Text<'de>;
            expecting!("a text");
            fn visit_borrowed_str<E>(self, text: &'de str) -> Result<Self::Value, E> {
                Ok(Text(Some(Cow::Borrowed(text))))
            }
            fn visit_str<E>(self, text: &str) -> Result<Self::Value, E> {
                Ok(Text(Some(Cow::Owned(text.to_owned()))))
            }
            instead!(Text(None); null flag number list object);
        }
        from.deserialize_any(Wanted)
    }
}

/// A count of tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Count {
    /// Absent or null.
    #[default]
    NotGiven,
    Given(u64),
    /// There, and not a count. What was used is then unknown, which is not the
    /// same as nothing used.
    Odd,
}

impl Count {
    pub fn get(self) -> Option<u64> {
        match self {
            Self::Given(count) => Some(count),
            Self::NotGiven | Self::Odd => None,
        }
    }
}

impl<'de> Deserialize<'de> for Count {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Wanted;
        impl<'de> Visitor<'de> for Wanted {
            type Value = Count;
            expecting!("a count");
            fn visit_u64<E>(self, count: u64) -> Result<Count, E> {
                Ok(Count::Given(count))
            }
            fn visit_i64<E>(self, count: i64) -> Result<Count, E> {
                Ok(u64::try_from(count).map_or(Count::Odd, Count::Given))
            }
            fn visit_f64<E>(self, count: f64) -> Result<Count, E> {
                // `3.0` is a count. Beyond 2^53 a float no longer says which.
                let whole = count.fract() == 0.0 && (0.0..9e15).contains(&count);
                Ok(if whole {
                    Count::Given(count as u64)
                } else {
                    Count::Odd
                })
            }
            instead!(Count::NotGiven; null);
            instead!(Count::Odd; flag text list object);
        }
        from.deserialize_any(Wanted)
    }
}

/// A count that may be written as a text, as some write what can have 64 bits.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Whole(pub Option<u64>);

impl<'de> Deserialize<'de> for Whole {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Wanted;
        impl<'de> Visitor<'de> for Wanted {
            type Value = Whole;
            expecting!("a whole number");
            fn visit_u64<E>(self, number: u64) -> Result<Whole, E> {
                Ok(Whole(Some(number)))
            }
            fn visit_str<E>(self, number: &str) -> Result<Whole, E> {
                Ok(Whole(number.parse().ok()))
            }
            fn visit_i64<E>(self, _: i64) -> Result<Whole, E> {
                Ok(Whole(None))
            }
            fn visit_f64<E>(self, _: f64) -> Result<Whole, E> {
                Ok(Whole(None))
            }
            instead!(Whole(None); null flag list object);
        }
        from.deserialize_any(Wanted)
    }
}

/// An amount of money.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Amount(pub Option<f64>);

impl<'de> Deserialize<'de> for Amount {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Wanted;
        impl<'de> Visitor<'de> for Wanted {
            type Value = Amount;
            expecting!("an amount");
            fn visit_f64<E>(self, amount: f64) -> Result<Amount, E> {
                Ok(Amount(Some(amount)))
            }
            fn visit_u64<E>(self, amount: u64) -> Result<Amount, E> {
                Ok(Amount(Some(amount as f64)))
            }
            fn visit_i64<E>(self, amount: i64) -> Result<Amount, E> {
                Ok(Amount(Some(amount as f64)))
            }
            instead!(Amount(None); null flag text list object);
        }
        from.deserialize_any(Wanted)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Flag(pub Option<bool>);

impl Flag {
    pub fn is_set(self) -> bool {
        self.0 == Some(true)
    }
}

impl<'de> Deserialize<'de> for Flag {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Wanted;
        impl<'de> Visitor<'de> for Wanted {
            type Value = Flag;
            expecting!("true or false");
            fn visit_bool<E>(self, flag: bool) -> Result<Flag, E> {
                Ok(Flag(Some(flag)))
            }
            instead!(Flag(None); null number text list object);
        }
        from.deserialize_any(Wanted)
    }
}

/// What a field holds, when only one kind of value makes sense in it.
#[derive(Debug, Clone, PartialEq)]
pub enum Loose<T> {
    /// Absent or null.
    NotGiven,
    Given(T),
    /// There, and something else.
    Odd,
}

impl<T> Loose<T> {
    pub fn get(&self) -> Option<&T> {
        match self {
            Self::Given(value) => Some(value),
            Self::NotGiven | Self::Odd => None,
        }
    }

    pub fn given(self) -> Option<T> {
        match self {
            Self::Given(value) => Some(value),
            Self::NotGiven | Self::Odd => None,
        }
    }

    pub fn is_odd(&self) -> bool {
        matches!(self, Self::Odd)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Object<T>(pub Loose<T>);

impl<T> Default for Object<T> {
    fn default() -> Self {
        Self(Loose::NotGiven)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Wanted<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Wanted<T> {
            type Value = Object<T>;
            expecting!("an object");
            fn visit_map<A: MapAccess<'de>>(self, object: A) -> Result<Self::Value, A::Error> {
                let value = T::deserialize(MapAccessDeserializer::new(object));
                value.map(|value| Object(Loose::Given(value)))
            }
            instead!(Object(Loose::NotGiven); null);
            instead!(Object(Loose::Odd); flag number text list);
        }
        from.deserialize_any(Wanted(PhantomData))
    }
}

/// A list of objects, with one that is odd for each element that is no object.
#[derive(Debug, Clone, PartialEq)]
pub struct List<T>(pub Loose<Vec<Object<T>>>);

impl<T> Default for List<T> {
    fn default() -> Self {
        Self(Loose::NotGiven)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for List<T> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Wanted<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for Wanted<T> {
            type Value = List<T>;
            expecting!("a list");
            fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Self::Value, A::Error> {
                let mut objects = Vec::new();
                while let Some(object) = list.next_element()? {
                    objects.push(object);
                }
                Ok(List(Loose::Given(objects)))
            }
            instead!(List(Loose::NotGiven); null);
            instead!(List(Loose::Odd); flag number text object);
        }
        from.deserialize_any(Wanted(PhantomData))
    }
}

/// What `take` makes of the elements of a list, at most `most`. Each is dropped before the
/// next is read, so a long list takes no more room than what is kept of it.
pub fn pick<'de, D, T, U>(
    from: D,
    most: usize,
    take: impl FnMut(T) -> Option<U>,
) -> Result<Vec<U>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    struct Wanted<T, F>(usize, F, PhantomData<T>);
    impl<'de, T, U, F> Visitor<'de> for Wanted<T, F>
    where
        T: Deserialize<'de>,
        F: FnMut(T) -> Option<U>,
    {
        type Value = Vec<U>;
        expecting!("a list");
        fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Vec<U>, A::Error> {
            let Self(most, mut take, _) = self;
            let mut picked = vec![];
            while picked.len() < most {
                let Some(one) = list.next_element()? else {
                    return Ok(picked);
                };
                picked.extend(take(one));
            }
            while list.next_element::<IgnoredAny>()?.is_some() {}
            Ok(picked)
        }
        instead!(vec![]; null flag number text object);
    }
    from.deserialize_any(Wanted(most, take, PhantomData))
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Inner {
        n: Count,
    }

    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Loose<'a> {
        #[serde(borrow)]
        text: Text<'a>,
        count: Count,
        amount: Amount,
        flag: Flag,
        object: Object<Inner>,
        list: List<Inner>,
    }

    /// Every field given every kind of value: only the wanted kind is taken, and
    /// none of the others stops the fields after it from being read.
    #[test]
    fn an_unexpected_value_costs_only_its_own_field() {
        for value in [
            "null",
            "true",
            "-7",
            "2.5",
            r#""x""#,
            r#"[1,{"n":2},[3]]"#,
            r#"{"n":4,"z":{}}"#,
        ] {
            let line = format!(
                r#"{{"text":{value},"count":{value},"amount":{value},"flag":{value},"object":{value},"list":{value}}}"#
            );
            let read: Loose = serde_json::from_str(&line).unwrap();
            assert_eq!(read.text.get(), (value == r#""x""#).then_some("x"));
            let count = if value == "null" {
                Count::NotGiven
            } else {
                Count::Odd
            };
            assert_eq!(read.count, count, "{value}");
            let amount = match value {
                "-7" => Some(-7.0),
                "2.5" => Some(2.5),
                _ => None,
            };
            assert_eq!(read.amount, Amount(amount));
            assert_eq!(read.flag.is_set(), value == "true");
            assert_eq!(
                read.object.0.get().map(|inner| inner.n),
                value.starts_with('{').then_some(Count::Given(4))
            );
            let list = read.list.0.get().map(|list| {
                let counts = list.iter().map(|one| one.0.get().map(|inner| inner.n));
                counts.collect::<Vec<_>>()
            });
            let expected = vec![None, Some(Count::Given(2)), None];
            assert_eq!(list, value.starts_with('[').then_some(expected));
            let odd = (read.object.0.is_odd(), read.list.0.is_odd());
            let is = |kind: char| value == "null" || value.starts_with(kind);
            assert_eq!(odd, (!is('{'), !is('[')));
        }
    }

    #[test]
    fn a_whole_number_is_a_count_however_it_is_written() {
        let count = |text: &str| serde_json::from_str::<Count>(text).unwrap();
        assert_eq!(count("0"), Count::Given(0));
        assert_eq!(count("3.0"), Count::Given(3));
        assert_eq!(count("1.5"), Count::Odd);
        assert_eq!(count("1e300"), Count::Odd);
    }
}
