//! Demo game rules: collect every crystal before the timer expires.

/// What the demo is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// Timer runs and input moves the player.
    Playing,
    /// Frozen pending Space.
    Paused,
    /// All crystals collected.
    Won,
    /// Timer elapsed.
    Lost,
}

/// Score and timer for the crystal-collection demo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    score: u32,
    total: u32,
    remaining_ns: u64,
    duration_ns: u64,
    elapsed_ns: u64,
    status: Status,
}

impl Game {
    /// A running game with `total` collectibles and `duration_ns` on the clock.
    pub fn new(total: u32, duration_ns: u64) -> Self {
        Self {
            score: 0,
            total,
            remaining_ns: duration_ns,
            duration_ns,
            elapsed_ns: 0,
            status: Status::Playing,
        }
    }

    /// Collected crystals.
    pub fn score(&self) -> u32 {
        self.score
    }

    /// Crystals needed to win.
    pub fn total(&self) -> u32 {
        self.total
    }

    /// Simulated nanoseconds left.
    pub fn remaining_ns(&self) -> u64 {
        self.remaining_ns
    }

    /// Total simulated time since start/reset.
    pub fn elapsed_ns(&self) -> u64 {
        self.elapsed_ns
    }

    /// Current status.
    pub fn status(&self) -> Status {
        self.status
    }

    /// Whether gameplay input should move the camera and advance the clock.
    pub fn is_playing(&self) -> bool {
        self.status == Status::Playing
    }

    /// Whole seconds left, rounded up for display.
    pub fn seconds_left(&self) -> u64 {
        self.remaining_ns.div_ceil(1_000_000_000)
    }

    /// Pauses a running game or resumes a paused one.
    pub fn toggle_pause(&mut self) {
        self.status = match self.status {
            Status::Playing => Status::Paused,
            Status::Paused => Status::Playing,
            Status::Won | Status::Lost => self.status,
        };
    }

    /// Pauses without changing a finished game.
    pub fn pause(&mut self) {
        if self.status == Status::Playing {
            self.status = Status::Paused;
        }
    }

    /// Resumes a game paused by focus loss.
    pub fn resume(&mut self) {
        if self.status == Status::Paused {
            self.status = Status::Playing;
        }
    }

    /// Advances the simulated clock. Does nothing unless `Playing`.
    pub fn advance(&mut self, simulated_ns: u64) {
        if self.status != Status::Playing || simulated_ns == 0 {
            return;
        }
        self.elapsed_ns = self.elapsed_ns.saturating_add(simulated_ns);
        self.remaining_ns = self.remaining_ns.saturating_sub(simulated_ns);
        if self.remaining_ns == 0 {
            self.status = Status::Lost;
        }
    }

    /// Records collected crystals and switches to `Won` when the goal is met.
    pub fn collect(&mut self, count: u32) {
        if self.status != Status::Playing || count == 0 {
            return;
        }
        self.score = self.score.saturating_add(count).min(self.total);
        if self.score >= self.total {
            self.status = Status::Won;
        }
    }

    /// Full reset of score, timer and status.
    pub fn reset(&mut self) {
        self.score = 0;
        self.remaining_ns = self.duration_ns;
        self.elapsed_ns = 0;
        self.status = Status::Playing;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = 1_000_000_000;

    #[test]
    fn timer_advances_only_while_playing_and_loses_at_zero() {
        let mut game = Game::new(2, 3 * SECOND);
        assert_eq!(game.seconds_left(), 3);
        game.advance(SECOND + SECOND / 2);
        assert_eq!(game.seconds_left(), 2);
        game.pause();
        game.advance(10 * SECOND);
        assert_eq!(game.seconds_left(), 2);
        assert_eq!(game.status(), Status::Paused);
        game.resume();
        game.advance(SECOND + SECOND / 2);
        assert_eq!(game.remaining_ns(), 0);
        assert_eq!(game.status(), Status::Lost);
        game.advance(SECOND);
        assert_eq!(game.remaining_ns(), 0);
    }

    #[test]
    fn collecting_all_crystals_wins_and_extra_is_clamped() {
        let mut game = Game::new(3, 60 * SECOND);
        game.collect(2);
        assert_eq!(game.score(), 2);
        assert_eq!(game.status(), Status::Playing);
        game.collect(5);
        assert_eq!(game.score(), 3);
        assert_eq!(game.status(), Status::Won);
        game.collect(1);
        assert_eq!(game.score(), 3);
        game.advance(SECOND);
        assert_eq!(game.elapsed_ns(), 0, "finished game is frozen");
    }

    #[test]
    fn pause_is_a_noop_for_finished_games_and_reset_restores_everything() {
        let mut game = Game::new(1, 5 * SECOND);
        game.collect(1);
        game.toggle_pause();
        assert_eq!(game.status(), Status::Won);
        game.reset();
        assert_eq!(game.status(), Status::Playing);
        assert_eq!(game.score(), 0);
        assert_eq!(game.seconds_left(), 5);
        assert_eq!(game.elapsed_ns(), 0);
    }
}
