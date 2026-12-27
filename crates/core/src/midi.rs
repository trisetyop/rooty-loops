//! Parsing pesan MIDI yang dipakai: note on dan note off.

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    On {
        pitch: u8,
        velocity: u8,
    },
    Off {
        pitch: u8,
    },
    /// Semua not dilepas (CC 120/123).
    AllOff,
}

pub fn parse(message: &[u8]) -> Option<Event> {
    let &[status, a, b, ..] = message else {
        return None;
    };
    if a > 127 || b > 127 {
        return None;
    }
    match status & 0xf0 {
        0x90 if b > 0 => Some(Event::On {
            pitch: a,
            velocity: b,
        }),
        // Note on dengan velocity 0 berarti note off.
        0x80 | 0x90 => Some(Event::Off { pitch: a }),
        0xb0 if a == 120 || a == 123 => Some(Event::AllOff),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_notes_on_any_midi_channel() {
        let on = Event::On {
            pitch: 60,
            velocity: 90,
        };
        assert_eq!(parse(&[0x93, 60, 90]), Some(on));
        assert_eq!(parse(&[0x90, 60, 0]), Some(Event::Off { pitch: 60 }));
        assert_eq!(parse(&[0x81, 60, 64]), Some(Event::Off { pitch: 60 }));
        assert_eq!(parse(&[0xb0, 123, 0]), Some(Event::AllOff));
        assert_eq!(parse(&[0xf8]), None);
        assert_eq!(parse(&[0x90, 200, 10]), None);
    }
}
