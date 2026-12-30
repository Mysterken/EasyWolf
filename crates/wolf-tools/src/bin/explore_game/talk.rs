//! Reading messages and answering choices.

use crate::bot::{Bot, action, cancel, held};
use crate::{CHOICE_CLOSE_TICKS, CHOICE_REPEATS_PER_OPTION, Prologue, Run, TYPE_TICK_LIMIT};
use wolf_core::Direction;
use wolf_core::message::ShownMessage;

impl Bot {
    /// Lets the typewriter finish the open message, then dismisses it.
    pub(crate) fn read_message(&mut self) -> Run {
        // A fuzz run now and then presses before the typewriter is done.
        if self.options.fuzz && self.rng.chance(25) {
            let early = if self.rng.chance(50) {
                action()
            } else {
                cancel()
            };
            self.tap(early)?;
        }
        for _ in 0..TYPE_TICK_LIMIT {
            if self.options.fast_sim {
                // The text is shown at once, up to a `\!` that holds it.
                self.host.events.finish_message_reveal();
                self.check_texts();
            }
            if self
                .host
                .events
                .shown_message()
                .is_none_or(ShownMessage::is_complete)
            {
                break;
            }
            if self.options.fast_sim
                && self
                    .host
                    .events
                    .shown_message()
                    .is_some_and(ShownMessage::awaits_confirm)
            {
                // A `\!` waits for the key: press it, the text goes on.
                return self.tap(action());
            }
            self.tick()?;
        }
        if self.host.events.shown_message().is_some() {
            self.messages += 1;
            self.tap(action())?;
        }
        Ok(())
    }

    /// Picks an option by policy and confirms it.
    pub(crate) fn answer_choice(&mut self) -> Run {
        let Some(prompt) = self.host.events.interpreter.choices() else {
            return Ok(());
        };
        let options = prompt.options.clone();
        let key = options.join("|");
        if self.last_prompt.0 == key {
            self.last_prompt.1 += 1;
        } else {
            self.last_prompt = (key.clone(), 0);
        }
        // The message above the prompt must be all shown before it reads
        // keys.
        if self.options.fast_sim {
            self.host.events.finish_message_reveal();
        }
        self.check_texts();
        let wanted = match self.forced_choice.take() {
            Some((forced_key, option)) if forced_key == key && option < options.len() => option,
            _ => self.choose(&options),
        };
        // The options not taken are branches to come back to.
        if self.options.branch_snapshots > 0 && options.len() > 1 {
            for option in (0..options.len()).filter(|&option| option != wanted) {
                self.checkpoint(&key, option, Some((key.clone(), option)));
            }
        }
        println!(
            "[tick {}] Map {}: choice {:?} -> {:?}",
            self.ticks,
            self.map,
            options,
            options.get(wanted)
        );
        // The cursor wraps; at most one lap reaches any option.
        for _ in 0..=options.len() {
            let Some(prompt) = self.host.events.interpreter.choices() else {
                return Ok(());
            };
            if prompt.cursor == wanted {
                break;
            }
            self.tap(held(Direction::Down))?;
        }
        self.choices_answered += 1;
        self.tap(action())?;
        // The prompt closes a tick or two after the confirm; the same
        // prompt still open then is the answer being taken, not a new one.
        for _ in 0..CHOICE_CLOSE_TICKS {
            if self.host.events.interpreter.choices().is_none() {
                break;
            }
            self.tick()?;
        }
        Ok(())
    }

    /// The option to answer: the prologue prompt by policy, else the first,
    /// moving on after the same prompt keeps coming back (a fuzz run picks
    /// any).
    pub(crate) fn choose(&mut self, options: &[String]) -> usize {
        let lower: Vec<String> = options.iter().map(|o| o.to_lowercase()).collect();
        let skip = |text: &str| text.contains("skip") || text.contains("スキップ");
        let view = |text: &str| text.contains("view") || text.contains("見");
        let by_policy = lower.iter().position(|text| match self.options.prologue {
            Prologue::Skip => skip(text),
            Prologue::View => view(text) && !skip(text),
        });
        if self.options.fuzz && by_policy.is_none() {
            return self
                .rng
                .below(u32::try_from(options.len()).unwrap_or(u32::MAX))
                as usize;
        }
        by_policy.unwrap_or_else(|| {
            let lap = (self.last_prompt.1 / CHOICE_REPEATS_PER_OPTION) as usize;
            lap % options.len().max(1)
        })
    }

    // -----------------------------------------------------------------------
    // Ticks, invariants and bookkeeping
    // -----------------------------------------------------------------------
}
