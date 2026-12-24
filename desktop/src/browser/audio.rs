use super::{boolean, children, elements, text, value, Browser};
use objc2_application_services::{AXError, AXUIElement};
use objc2_core_foundation::{CFBoolean, CFNumber, CFRetained, CFString};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AudioState {
    Playing,
    Muted,
}

struct MutedTab {
    tab: CFRetained<AXUIElement>,
    browser: Browser,
    host: Option<String>,
    last_press: Instant,
}

#[derive(Default)]
pub struct TabAudio {
    muted: Vec<MutedTab>,
}

impl TabAudio {
    pub fn has_muted_tabs(&self) -> bool {
        !self.muted.is_empty()
    }

    pub(super) fn observe(
        &mut self,
        browser: Browser,
        window: &AXUIElement,
        host: Option<&str>,
        blocked: bool,
    ) {
        if browser == Browser::Registered || (!blocked && self.muted.is_empty()) {
            return;
        }
        let Some(tab) = selected_tab(window) else {
            return;
        };
        let tracked = self.muted.iter_mut().find(|muted| muted.tab == tab);
        if let Some(tracked) = tracked {
            tracked.host = host.map(str::to_owned);
            if blocked && tracked.last_press.elapsed() < Duration::from_secs(1) {
                return; // Give the browser time to publish the changed audio state.
            }
            if blocked && mute(browser, &tab) {
                tracked.last_press = Instant::now();
            }
        } else if blocked && mute(browser, &tab) {
            self.muted.push(MutedTab {
                tab,
                browser,
                host: host.map(str::to_owned),
                last_press: Instant::now(),
            });
        }
    }

    pub fn release_allowed(&mut self, is_blocked: impl Fn(&str) -> bool) {
        self.muted.retain(|entry| {
            if text(&entry.tab, "AXRole").is_none() {
                return false; // The browser or tab closed.
            }
            if entry.host.as_deref().is_some_and(&is_blocked) {
                return true;
            }
            match audio_control(entry.browser, &entry.tab) {
                Some((AudioState::Muted, button)) => !press(&button),
                Some((AudioState::Playing, _)) => false, // Already unmuted in the browser.
                None => true, // Retry if the browser temporarily hid its tab controls.
            }
        });
    }
}

fn selected_tab(window: &AXUIElement) -> Option<CFRetained<AXUIElement>> {
    let mut queue: VecDeque<_> = children(window)
        .into_iter()
        .map(|child| (child, false))
        .collect();
    let mut selected = None;
    for _ in 0..180 {
        let Some((element, in_tab_strip)) = queue.pop_front() else {
            break;
        };
        match text(&element, "AXRole").as_deref() {
            Some(
                "AXWebArea" | "AXDocument" | "AXToolbar" | "AXButton" | "AXMenu" | "AXMenuButton",
            ) => continue,
            Some("AXTabGroup") => {
                let active = elements(&element, "AXSelectedChildren", 2);
                if active.len() > 1 {
                    return None; // Several selected tabs do not identify the active page.
                }
                if let Some(tab) = active.into_iter().next().filter(|tab| {
                    matches!(
                        text(tab, "AXRole").as_deref(),
                        Some("AXTab" | "AXTabButton" | "AXRadioButton")
                    )
                }) {
                    if selected.replace(tab).is_some() {
                        return None;
                    }
                    continue;
                }
                let tabs = elements(&element, "AXTabs", 128);
                let tabs = if tabs.is_empty() {
                    children(&element)
                } else {
                    tabs
                };
                queue.extend(tabs.into_iter().map(|tab| (tab, true)));
            }
            Some("AXTab" | "AXTabButton") | Some("AXRadioButton") if in_tab_strip => {
                let selected_value = value(&element, "AXValue").is_some_and(|value| {
                    value
                        .downcast_ref::<CFBoolean>()
                        .is_some_and(CFBoolean::value)
                        || value.downcast_ref::<CFNumber>().and_then(CFNumber::as_i32) == Some(1)
                });
                if (boolean(&element, "AXSelected") || selected_value)
                    && selected.replace(element).is_some()
                {
                    return None;
                }
            }
            _ => queue.extend(
                children(&element)
                    .into_iter()
                    .map(|child| (child, in_tab_strip)),
            ),
        }
    }
    selected
}

fn mute(browser: Browser, tab: &AXUIElement) -> bool {
    audio_control(browser, tab)
        .is_some_and(|(state, button)| state == AudioState::Playing && press(&button))
}

fn audio_control(
    browser: Browser,
    tab: &AXUIElement,
) -> Option<(AudioState, CFRetained<AXUIElement>)> {
    let tab_state = (browser == Browser::Chromium)
        .then(|| {
            ["AXTitle", "AXDescription", "AXHelp"]
                .into_iter()
                .find_map(|attribute| chromium_audio_state(&text(tab, attribute)?))
        })
        .flatten();
    let mut queue: VecDeque<_> = children(tab).into();
    for _ in 0..32 {
        let button = queue.pop_front()?;
        match text(&button, "AXRole").as_deref() {
            Some("AXButton" | "AXMenuButton") => {
                for attribute in ["AXTitle", "AXDescription", "AXHelp"] {
                    let Some(label) = text(&button, attribute) else {
                        continue;
                    };
                    let label = label.trim().to_ascii_lowercase();
                    let state = match label.as_str() {
                        "mute tab" if browser == Browser::Chromium => tab_state,
                        "mute tab" | "mute this tab" | "mute audio" => Some(AudioState::Playing),
                        "unmute tab" | "unmute this tab" | "unmute audio" => {
                            Some(AudioState::Muted)
                        }
                        _ => None,
                    };
                    if let Some(state) = state {
                        return Some((state, button));
                    }
                }
            }
            Some("AXWebArea" | "AXDocument") => continue,
            _ => queue.extend(children(&button)),
        }
    }
    None
}

fn chromium_audio_state(label: &str) -> Option<AudioState> {
    // Chromium can call the toggle "Mute tab" even when the audio is already muted.
    // Browser status follows the title and precedes details such as memory usage.
    label
        .rsplit(" - ")
        .find_map(|part| match part.trim().to_ascii_lowercase().as_str() {
            "audio playing" => Some(AudioState::Playing),
            "audio muted" => Some(AudioState::Muted),
            _ => None,
        })
}

fn press(button: &AXUIElement) -> bool {
    if value(button, "AXEnabled")
        .and_then(|enabled| enabled.downcast::<CFBoolean>().ok())
        .is_some_and(|enabled| !enabled.value())
    {
        return false;
    }
    // Call the browser-owned button directly, without focusing the tab or moving the mouse.
    unsafe { button.perform_action(&CFString::from_static_str("AXPress")) == AXError::Success }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chromium_reports_the_actual_state_even_with_a_static_mute_label() {
        assert_eq!(
            chromium_audio_state("Instagram - Audio playing - Memory usage - 247 MB"),
            Some(AudioState::Playing)
        );
        assert_eq!(
            chromium_audio_state("Instagram - Audio playing - Audio muted - Memory usage - 247 MB"),
            Some(AudioState::Muted)
        );
        assert_eq!(chromium_audio_state("Instagram"), None);
    }
}
