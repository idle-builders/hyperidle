//! AppKit's spell checker, which finds each text's language itself, as Chromium's does on the
//! Mac. Apart from the app because it takes unsafe calls.

/// Asks about `text` and returns at once. `done` gets the misspelled words as (start, length)
/// in UTF-16 units, later, on a queue of AppKit's; or never.
#[cfg(target_os = "macos")]
pub fn check(text: &str, done: impl FnOnce(Vec<(usize, usize)>) + Send + 'static) {
    use objc2_app_kit::NSSpellChecker;
    use objc2_foundation::{NSArray, NSOrthography, NSRange, NSString};
    use objc2_foundation::{NSTextCheckingResult, NSTextCheckingType as Type};
    use std::ptr::NonNull;
    use std::sync::Mutex;

    let done = Mutex::new(Some(done));
    let answered = block2::RcBlock::new(
        move |_: isize,
              results: NonNull<NSArray<NSTextCheckingResult>>,
              _: NonNull<NSOrthography>,
              _: isize| {
            let Some(done) = done.lock().ok().and_then(|mut d| d.take()) else {
                return;
            };
            // SAFETY: AppKit passes a valid array for the time of the call.
            let results = unsafe { results.as_ref() };
            let found = results
                .iter()
                .filter(|r| r.resultType().contains(Type::Spelling))
                .map(|r| (r.range().location, r.range().length));
            done(found.collect());
        },
    );
    let text = NSString::from_str(text);
    // SAFETY: the range is the whole string, and the block owns all it uses.
    unsafe {
        NSSpellChecker::sharedSpellChecker()
            .requestCheckingOfString_range_types_options_inSpellDocumentWithTag_completionHandler(
                &text,
                NSRange::new(0, text.length()),
                Type::Spelling.0,
                None,
                0,
                Some(&answered),
            );
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    #[ignore = "asks this Mac's own dictionaries"]
    fn the_mac_finds_a_misspelled_word() {
        let (answer, answered) = std::sync::mpsc::channel();
        super::check("👍 This sentnce is fine.", move |found| {
            let _ = answer.send(found);
        });
        let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let found = loop {
            if let Ok(found) = answered.try_recv() {
                break found;
            }
            assert!(std::time::Instant::now() < until, "no answer");
            std::thread::yield_now();
        };
        assert_eq!(found, [(8, 7)]);
    }
}
