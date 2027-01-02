//! Pure budget accounting for bounded direct reads.
//!
//! Input is the decoded byte count supplied by the trusted transport adapter.
//! The adapter must enforce the requested cap before allocating the response.
//! Output is the Radar pretty-JSON wire size, including its trailing newline.
//! This module neither reads a response nor allocates a serialized output.

use serde::Serialize;
use std::{
    fmt,
    io::{self, Write},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadBudgetError {
    InputExhausted,
    InputExceeded { remaining: usize, decoded: usize },
    OutputExceeded { limit: usize },
    OutputEncoding,
}

impl fmt::Display for ReadBudgetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InputExhausted => {
                f.write_str("Read input budget exhausted before the next request")
            }
            Self::InputExceeded { remaining, decoded } => write!(
                f,
                "Decoded read input ({decoded} bytes) exceeds remaining budget ({remaining} bytes)"
            ),
            Self::OutputExceeded { limit } => write!(f, "Radar output exceeded {limit} bytes"),
            Self::OutputEncoding => f.write_str("Radar output could not be encoded as JSON"),
        }
    }
}

impl std::error::Error for ReadBudgetError {}

/// Per-operation bounds, not a transport/session or cache authority.
#[derive(Debug)]
pub struct ReadBudget {
    remaining_input: usize,
    output_limit: usize,
}

impl ReadBudget {
    pub fn new(input_limit: usize, output_limit: usize) -> Result<Self, ReadBudgetError> {
        if input_limit == 0 {
            return Err(ReadBudgetError::InputExhausted);
        }
        if output_limit == 0 {
            return Err(ReadBudgetError::OutputExceeded { limit: 0 });
        }
        Ok(Self {
            remaining_input: input_limit,
            output_limit,
        })
    }

    /// Refuse an additional request when the cumulative budget is exhausted.
    pub fn next_input_limit(&self) -> Result<usize, ReadBudgetError> {
        if self.remaining_input == 0 {
            return Err(ReadBudgetError::InputExhausted);
        }
        Ok(self.remaining_input)
    }

    /// Charge only an accepted transport response. An adapter reporting more
    /// than the requested cap fails without underflow or accepting its page.
    pub fn charge_input(&mut self, decoded_bytes: usize) -> Result<(), ReadBudgetError> {
        self.remaining_input = self.remaining_input.checked_sub(decoded_bytes).ok_or(
            ReadBudgetError::InputExceeded {
                remaining: self.remaining_input,
                decoded: decoded_bytes,
            },
        )?;
        Ok(())
    }

    /// Measure serialization using exactly Radar's pretty JSON format and
    /// trailing newline. A counting writer rejects excess before allocation;
    /// no serialized output buffer is created. This is a wire-size check, not
    /// a general bound on the in-memory parsed JSON tree.
    pub fn check_pretty_output<T: Serialize + ?Sized>(
        &self,
        value: &T,
    ) -> Result<usize, ReadBudgetError> {
        let mut writer = CountingWriter {
            remaining: self.output_limit,
            exceeded: false,
        };
        let serialized = serde_json::to_writer_pretty(&mut writer, value);
        if writer.exceeded {
            return Err(ReadBudgetError::OutputExceeded {
                limit: self.output_limit,
            });
        }
        serialized.map_err(|_| ReadBudgetError::OutputEncoding)?;
        writer
            .write_all(b"\n")
            .map_err(|_| ReadBudgetError::OutputExceeded {
                limit: self.output_limit,
            })?;
        Ok(self.output_limit - writer.remaining)
    }
}

struct CountingWriter {
    remaining: usize,
    exceeded: bool,
}

impl Write for CountingWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(remaining) = self.remaining.checked_sub(bytes.len()) else {
            self.exceeded = true;
            return Err(io::Error::other("Radar output byte limit exceeded"));
        };
        self.remaining = remaining;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn input_zero_exact_exceeded_and_checked_arithmetic() {
        assert!(matches!(
            ReadBudget::new(0, 1),
            Err(ReadBudgetError::InputExhausted)
        ));
        assert!(matches!(
            ReadBudget::new(1, 0),
            Err(ReadBudgetError::OutputExceeded { limit: 0 })
        ));
        let mut budget = ReadBudget::new(5, 1).unwrap();
        assert_eq!(budget.next_input_limit(), Ok(5));
        assert_eq!(
            budget.charge_input(6),
            Err(ReadBudgetError::InputExceeded {
                remaining: 5,
                decoded: 6
            })
        );
        assert_eq!(budget.next_input_limit(), Ok(5));
        budget.charge_input(2).unwrap();
        assert_eq!(budget.next_input_limit(), Ok(3));
        budget.charge_input(3).unwrap();
        assert_eq!(
            budget.next_input_limit(),
            Err(ReadBudgetError::InputExhausted)
        );
        let mut huge = ReadBudget::new(usize::MAX, usize::MAX).unwrap();
        huge.charge_input(usize::MAX - 1).unwrap();
        assert_eq!(huge.next_input_limit(), Ok(1));
        assert_eq!(
            huge.charge_input(usize::MAX),
            Err(ReadBudgetError::InputExceeded {
                remaining: 1,
                decoded: usize::MAX
            })
        );
        huge.charge_input(1).unwrap();
        assert_eq!(
            huge.next_input_limit(),
            Err(ReadBudgetError::InputExhausted)
        );
    }

    #[test]
    fn pretty_wire_cap_counts_utf8_escapes_indentation_and_newline() {
        for value in [
            json!(null),
            json!({"issue":{"summary":"Türkçe\n\"quotation\"","labels":["a","b"]}}),
        ] {
            let pretty = serde_json::to_string_pretty(&value).unwrap();
            let exact = pretty.len() + 1;
            assert_eq!(
                ReadBudget::new(1, exact + 1)
                    .unwrap()
                    .check_pretty_output(&value),
                Ok(exact)
            );
            assert_eq!(
                ReadBudget::new(1, exact)
                    .unwrap()
                    .check_pretty_output(&value),
                Ok(exact)
            );
            // Pretty JSON itself fits, but the newline does not.
            assert_eq!(
                ReadBudget::new(1, exact - 1)
                    .unwrap()
                    .check_pretty_output(&value),
                Err(ReadBudgetError::OutputExceeded { limit: exact - 1 })
            );
            assert_eq!(
                ReadBudget::new(1, 1).unwrap().check_pretty_output(&value),
                Err(ReadBudgetError::OutputExceeded { limit: 1 })
            );
        }
        assert_eq!(
            ReadBudget::new(1, usize::MAX)
                .unwrap()
                .check_pretty_output(&json!(null)),
            Ok(5)
        );
    }
}
