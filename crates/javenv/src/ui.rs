use std::cell::RefCell;

use indicatif::{ProgressBar, ProgressDrawTarget, ProgressStyle};
use javenv_env::Reporter;

/// Messages for people. They go to standard error; results go to standard output.
pub struct Ui {
    quiet: bool,
    bar: RefCell<Option<ProgressBar>>,
}

impl Ui {
    pub fn new(quiet: bool) -> Self {
        Self {
            quiet,
            bar: RefCell::new(None),
        }
    }

    pub fn status(&self, message: &str) {
        self.finish();
        if !self.quiet {
            eprintln!("{message}");
        }
    }

    pub fn warn(&self, message: &str) {
        self.finish();
        eprintln!("warning: {message}");
    }

    /// Removes the progress bar.
    pub fn finish(&self) {
        if let Some(bar) = self.bar.take() {
            bar.finish_and_clear();
        }
    }
}

impl Reporter for Ui {
    fn waiting(&self) {
        self.status("Waiting for another jv to finish...");
    }

    fn downloading(&self, done: u64, total: Option<u64>) {
        if self.quiet {
            return;
        }
        // Hidden automatically when standard error is not a terminal.
        self.bar
            .borrow_mut()
            .get_or_insert_with(|| {
                let style = match total {
                    Some(_) => "{bar:30} {bytes}/{total_bytes} {bytes_per_sec}",
                    None => "{spinner} {bytes} {bytes_per_sec}",
                };
                let style = ProgressStyle::with_template(style).expect("the template is valid");
                ProgressBar::with_draw_target(total, ProgressDrawTarget::stderr()).with_style(style)
            })
            .set_position(done);
    }

    fn extracting(&self) {
        self.status("Extracting...");
    }
}
