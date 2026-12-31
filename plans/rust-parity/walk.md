# The walk: every screen, state and feature, old app against new

Old app at `33b22b39c`. Verdicts: `same`, `differs`, `not tried`. Codes: SH shell, FI Find, NO notifications, ST start, CO conversations, BX messages, HU huddles, WK work, TK tasks, RV reviews, KN knowledge, DO documents, AP apps, PE people, TE teams, PL plugins, WF workflows, MC Mac.

## What was looked at, and what was not

- Every screen of `tools/parity/screens.json` (318) in light (1440×900), dark (1440×900) and narrow (900×800, light colours), side by side. Light was looked at on reduced sheets, so a 1–2 px difference may have slipped through there.
- Colours in dark: flat areas (backgrounds, borders, chips, buttons, avatars, washes) compared by machine and by eye. No colour is off, apart from embedded web content.
- `same` means: the pictures match in all three looks, a Rust test proves the behaviour, or the named code on both sides decides the result.
- The new app’s snapshot cannot show the inside of an app’s web page (black or blank).
- Not counted as differences: letter smoothing, the text cursor, hover marks and grey hover washes under a pointer one app has and the other does not (both apps have the wash), browser popups and tooltips that a screenshot of the old app cannot hold, drag shadows, the version number (releases start again), and differences made by the steps themselves (how far a list was scrolled, which tree folder was opened on the way).

## What differs, worst first

Use `walk/<look>/<name>-{old,native}-<look>.png`. All 954 pairs exist. Only 186 light pairs also have a joined image, against all 318 in each other look.

| # | Where | What differs | How bad | Package |
|---|---|---|---|---|
| 23 | Document edits around rules, tables, lists and code (DO26, DO51, DO76, DO77) | A few drags beside rules end elsewhere (the cases in `DIFFER`, field_tests.rs); ⇧ and an arrow that takes words out of or into a table ends elsewhere; some deletes at nested list and cell boundaries | low | open |
| 24 | Document keyboard focus (DO78–79) | The page’s own stop between the last and the first control is missing. Ctrl+Y does not restore a kill from another field | low | open |
| 3 | Line breaks and scrolling in documents (DO16, DO22–23, DO52) | Where an address or a dash may break differs; in a column narrower than a word the last letter moves down with its space | low | open |
| 7 | Screen reader in a written document (row E55 of `e-documents.md`, not tried with VoiceOver) | Letter boxes of joined and right-to-left letters; past 64 KiB wrong boxes and no headings | medium | open |
| 29 | A word wider than the pane, such as a long web address in a task title | Task title, brief, chip, summary and box let a long word overflow. The old pane scrolls to its end. Native clips it at the pane edge. Review text breaks the word in both. Rune scrolls only as far as the direct children of what scrolls reach (`scroll/x/overflow.rs`) and tells no one how far a wrapped word sticks out | low | 14.4 |
| 31 | Time of a workflow step (WF19, `workflow-edit-new-time`) | Both have separate hour and minute parts and a clock button. The native picker has two scrolling lists and always uses 24 hours. | low | owner |
| 32 | Selecting text with the mouse or ⌘A outside messages and documents | Old takes any words of the window into one selection, sidebar and lists included. New selects titles, facts, messages, cards and review and document text, each block by itself except inside a conversation, a task’s log, a document, a review part and an answer. Words in lists, rows and buttons cannot be selected | low | 14.7 |
| 33 | ⇧Tab into a long sidebar list (SH81) | Old reaches its last row first. New reaches the last row through 200 entries. Above that, it can skip rows below the mounted window | low | 14.7 |
| 34 | Tab after a control disappears (SH82) | After closing Find or choosing All teams with Return, the next Tab starts at Find. Old continues from the control that went away | low | 14.7 |

Previously recorded exceptions (see the named rows for scope):

| # | Where | What differs | Why |
|---|---|---|---|
| 6 | Pages inside reviews and cards (`review-pages`, `review-wide-*`) | Words a few px narrower; the page’s own button looks flatter | The page is drawn by two different web engines (Chromium in old, WebKit in new). The app cannot change that |
| 16 | View menu (MC6, J12) | Zoom kept by workspace folder instead of server host. Development builds lack Reload and Developer Tools | Forced difference in J12 |
| 17 | Leaving a conversation or task, or losing the send response (BX16, TK62) | Draft kept on disk and delivery can be checked | C46 |
| 18 | Dictation (HU9) | Empty result keeps selection, draft saved, stuck helper stopped | C61 |
| 19 | Startup errors (MC14, MC31) | Short host reason and no shared-mode dialog for a missing URL | Workspace model, J38 |
| 21 | Runner stops where notifications are unsupported (MC26) | Old has an error box for a system without notifications | Cannot happen: Electron calls them unsupported only on a system without a notification service, and every Mac has one |
| 25 | Highlight past a line’s end (DO80) | Stops at the text’s end, old goes one space further | The UI library suppresses padding at wrapped edges. Selection rectangles lack the break kind and byte range for each line |
| 26 | Huddle, leaving and joining again quickly (HU5) | New connects both, old can leave both silent | The old silence is an accident of timing, not something the app does. Shown to the owner, 2026-12-28 |
| 27 | Keys in the message box (BX22) | Caret or selection differs in a few key cases; Return with unfinished Japanese letters does not send, old sends them | The caret places need the drawn lines, which only the UI library has. Return belongs to the input method. Shown to the owner, 2026-12-28 |
| 28 | Start at login (MC13) | Off until chosen, old registers once | Owner choice, J20 |
| 11 | A focused link (row A82) | Ring is inside the link, old draws it outside | The UI library draws a link’s ring inside its box (`rune-text-types/src/span/link.rs`), and widening the box moves the words around it |
| 22 | Silent shared server at login (MC32) | Box after ten minutes of tries, old after 30 seconds | The owner’s own “Start at login” (J20): the network is often not up when a Mac logs in |
| 9 | Cut text in sidebar rows, headers, card previews (SH22) | `trial...`, old `trial ...` | Forced by the UI library: its cut always drops the space before the dots, with no switch |

## Review pages in dark

The embedded page uses the system appearance in both implementations. Old `looks.ts` sets only the outer document’s `data-mode`. Choosing Dark on a light system left the review’s own `light dark` frame reporting light even as the shell turned dark (checked in Chromium). Native `crates/viewer/src/mac.rs` likewise leaves the WebKit view’s appearance to the system. Both use a light wrapper around a page that can opt into dark. Following a dark Mac should give both pages dark. Choosing Light on that Mac should still leave the page dark.

The dark capture emulates a dark system in Chromium but changes only the native shell. No 14.4 app change indicated. Check on a dark test Mac with `review-pages` in Like this computer, then Light. The real dark Mac was not tested.

## Counts

| Area | Rows | same | differs | not tried |
|---|---|---|---|---|
| Shell and navigation | 83 | 78 | 4 | 1 |
| Find and Ask | 36 | 36 | 0 | 0 |
| Notifications | 15 | 14 | 0 | 1 |
| First start, joining, settings | 13 | 13 | 0 | 0 |
| Conversations | 64 | 63 | 1 | 0 |
| Messages and message box | 23 | 21 | 2 | 0 |
| Huddles and dictation | 10 | 7 | 2 | 1 |
| Work | 2 | 2 | 0 | 0 |
| Tasks | 62 | 60 | 2 | 0 |
| Reviews | 45 | 41 | 3 | 1 |
| Knowledge | 1 | 1 | 0 | 0 |
| Documents and editor | 82 | 69 | 13 | 0 |
| Apps in documents | 6 | 6 | 0 | 0 |
| People and agents | 62 | 62 | 0 | 0 |
| Teams | 22 | 22 | 0 | 0 |
| Plugins | 21 | 21 | 0 | 0 |
| Workflows | 35 | 34 | 1 | 0 |
| Menus, windows and dialogs of the Mac | 33 | 26 | 6 | 1 |
| **All** | 615 | 576 | 34 | 5 |

## Shell and navigation

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| SH1 | Shell: sidebar beside the screen the address names | `App.tsx:30` | conversations; test `route_tests::every_address_reads_as_the_old_app_reads_it` | same |  | B38 |
| SH2 | Nothing drawn until your own row (or a refusal) arrives | `App.tsx:33` | test `sidebar_tests::nothing_is_drawn_until_your_own_row_or_a_refusal_arrives` | same | The first read or refusal opens the frame. Both keep the last result on reload. No sidebar or ⌘K during the wait. A fetch failure alone produces no refusal or separate notice in the old Shell. | B2 |
| SH3 | No person yet goes to first start | `App.tsx:37` | start; test `start_tests::a_mac_without_a_workspace_goes_to_the_first_start_page` | same |  | B2 |
| SH4 | Unknown address goes to Conversations | `App.tsx:103` | test `route_tests::every_address_reads_as_the_old_app_reads_it` | same |  | B8 |
| SH5 | Bare /conversations and /work open the last or first row | `Sidebar.tsx:674` | conversations, work; test `sidebar_tests::bare_conversations_and_work_open_their_first_item_without_adding_history` | same |  | D2 |
| SH6 | Bare /knowledge shows an empty pane beside the list | `App.tsx:96` | knowledge; test `sidebar_tests::work_without_tasks_says_so_and_bare_knowledge_is_empty` | same |  | B8 |
| SH7 | App beside a screen (?app=) splits the frame | `App.tsx:43` | conversation-app-beside; test `pane_tests::the_address_opens_the_pane_and_close_takes_only_it_away` | same |  | B2 |
| SH8 | Review opens in place of its thread (?review=) | `App.tsx:52` | review; test `review/tests::a_card_opens_the_page_and_back_returns_to_the_conversation` | same |  | D42 |
| SH9 | Looks: Light, Dark, Like this computer; repaints when the Mac changes | `looks.ts:7` | person-me; test `people/page_tests::pressing_a_look_repaints_at_once_and_is_kept_for_this_workspace` | same |  | B5 |
| SH10 | Find or ask button with ⌘K hint | `Sidebar.tsx:818` | conversations | same |  | B26 |
| SH11 | ⌘K or Ctrl+K opens Find anywhere | `Sidebar.tsx:541` | find; test `sidebar_tests::cmd_k_and_ctrl_k_find_from_any_screen` | same |  | B26 |
| SH12 | Bell with unread count; no badge at zero | `Sidebar.tsx:822` | bell, bell-empty | same |  | B15 |
| SH13 | Three spines Conversations, Work, Knowledge; chosen one marked | `Sidebar.tsx:844` | conversations, work, knowledge | same |  | D10 |
| SH14 | Count of what needs you on Conversations and Knowledge, never Work | `Sidebar.tsx:641` | conversations | same |  | E9 |
| SH15 | Spine click reopens the page last had there, else first row | `Sidebar.tsx:650` | test `sidebar_tests::each_section_comes_back_to_the_page_you_last_had_there` | same |  | E1 |
| SH16 | Spine click while writing a document only shows the list | `Sidebar.tsx:671` | test `sidebar_tests::while_you_write_the_conversations_hold_still` | same |  | B10 |
| SH17 | Address decides the spine; team and workflow pages show Work | `Sidebar.tsx:519` | team-product, workflow-weekly-themes; test `sidebar_tests::section_memory_handles_teams_workflows_query_addresses_deleted_pages_and_active_spine` | same |  | B15 |
| SH18 | Team page picks that team in Work | `Sidebar.tsx:601` | team-product; test `sidebar_tests::the_team_link_goes_to_its_page_and_a_team_page_picks_the_team` | same |  | B16 |
| SH19 | Row: title, age, state words or mark, who | `Sidebar.tsx:185` | conversations | same |  | D6 |
| SH20 | Row title bold when yours or new | `Sidebar.tsx:197` | conversations | same |  | D6 |
| SH21 | Row marks: ? input, eye review, @ mention, circle queued, half run, tick done, square stopped, word on hover | `Sidebar.tsx:104` | work; test `sidebar_lists_tests::a_task_is_marked_by_its_state_and_need` | same |  | D6 |
| SH22 | Long row title and preview are cut with an ellipsis | `app.css .nrow` | work | differs | Finding 9 (cannot be helped): old “trial ...”, new “trial...”. Rune’s cut search always drops blank letters before the dots (`text_layout/elision/fitting.rs`), with no switch. Only a private copy of its text layout, or invisible letters in every cut string (which screen readers and tests would read), would keep the space. | none |
| SH23 | Row hover tint and its button (Archive or Mark seen) | `Sidebar.tsx:214` | row-hover; test `design/nav_tests::a_rows_action_shows_for_the_pointer_or_for_its_own_focus_and_clicks_alone` | same |  | B19 |
| SH24 | Chosen row marked | `Sidebar.tsx:188` | conversation-trial-end | same |  | D6 |
| SH25 | Age words now, 12m, 8h, yesterday, Mon, 3 Sep | `sidebar-lists.ts:165` | conversations; test `sidebar_lists_tests::ages_step_from_now_to_a_date` | same |  | C23 |
| SH26 | Archive button only when archivable | `Sidebar.tsx:988` | row-hover; test `reader/tests::archive_is_hidden_while_something_waits_for_an_answer` | same |  | B20 |
| SH27 | New conversation button, marked while on its page | `Sidebar.tsx:875` | new-conversation; test `sidebar_tests::the_new_conversation_is_current_while_it_is_open` | same |  | B12 |
| SH28 | Conversations Inbox/My order switch, remembered | `Sidebar.tsx:881` | conversations-order; test `sidebar_tests::the_view_switch_is_remembered_and_a_broken_file_means_the_defaults` | same |  | B12 |
| SH29 | Work Inbox/My order switch, remembered | `Sidebar.tsx:952` | work-order; test `sidebar_tests::the_view_switch_is_remembered_and_a_broken_file_means_the_defaults` | same |  | B22 |
| SH30 | Knowledge Inbox/Tree switch, remembered | `Sidebar.tsx:965` | knowledge-tree; test `sidebar_tests::the_view_switch_is_remembered_and_a_broken_file_means_the_defaults` | same |  | B24 |
| SH31 | Inbox order: yours, then new, then rest | `sidebar-lists.ts:234` | conversations | same |  | D12 |
| SH32 | Mention row: @ mark, last sender, until read | `sidebar-lists.ts:264` | conversations; test `sidebar_lists_tests::a_mention_waits_on_you_until_you_have_read_it` | same |  | B19 |
| SH33 | Need rows: review eye; input ? and "X asks" | `sidebar-lists.ts:266` | conversations | same |  | B19 |
| SH34 | New reply row | `sidebar-lists.ts:276` | conversations | same |  | B19 |
| SH35 | Quiet row: "Name:" and last message preview | `sidebar-lists.ts:285` | conversations | same |  | B19 |
| SH36 | Sender "You" for yourself; system sender named | `sidebar-lists.ts:262` | conversations; test `sidebar_lists_tests::the_system_sender_reads_as_hyperidle_even_though_no_user_list_returns_it` | same |  | B19 |
| SH37 | My order: Pinned subhead, rule, rest by recency | `Sidebar.tsx:1021` | conversations-pinned; test `sidebar_lists_tests::my_order_puts_pinned_conversations_first_by_position_and_the_rest_by_recency` | same |  | B21 |
| SH38 | Drag a pinned row onto another reorders and saves | `Sidebar.tsx:736` | conversations-drag; test `sidebar_tests::a_row_dragged_onto_a_pinned_one_takes_its_place` | same | Old makes the row button draggable and sets only its id, never a drag image (Sidebar.tsx:189,1033). Chromium supplies the ghost outside the capture. Rune draws its own copy. Reordering is tested. Compare the ghosts separately in SH79. | B21 |
| SH39 | Archived fold with count, closed at first | `Sidebar.tsx:260` | conversations-archived; test `sidebar_tests::archived_folds_away_with_its_count_and_grows_by_twenty` | same |  | D8 |
| SH40 | Archived fold open, muted rows | `Sidebar.tsx:289` | conversations-archived-open | same |  | B20 |
| SH41 | Show more (N left), 20 at a time | `Sidebar.tsx:294` | conversations-archived-more; test `sidebar_tests::archived_folds_away_with_its_count_and_grows_by_twenty` | same |  | B20 |
| SH42 | Archived unfolds when you land on an archived one | `Sidebar.tsx:707` | test `sidebar_tests::opening_an_archived_conversation_unfolds_far_enough_once` | same |  | B20 |
| SH43 | Archive a conversation also marks its notices read | `Sidebar.tsx:718` | test `sidebar_tests::archive_resolves_then_reads_what_you_were_told_and_the_lists_again` | same |  | B20 |
| SH44 | Empty Conversations words | `Sidebar.tsx:508` | test `sidebar_tests::work_without_tasks_says_so_and_bare_knowledge_is_empty` | same |  | B15 |
| SH45 | All caught up. when only archived left | `Sidebar.tsx:1001` | conversations-archived; test `sidebar_tests::only_archived_conversations_read_as_all_caught_up` | same |  | B20 |
| SH46 | While writing in a document the list holds still, "N new since you started · it waits here" | `Sidebar.tsx:976` | test `sidebar_tests::while_you_write_the_conversations_hold_still` | same |  | E9 |
| SH47 | Work team picker button | `Sidebar.tsx:896` | work-team | same |  | D7 |
| SH48 | Team menu with tick and counts "N tasks" | `Sidebar.tsx:923` | team-menu; test `sidebar_tests::the_picker_lists_every_team_with_its_open_tasks_and_narrows_work_to_one` | same |  | D7 |
| SH49 | The team › link when one team is picked | `Sidebar.tsx:913` | work-team; test `sidebar_tests::the_team_link_goes_to_its_page_and_a_team_page_picks_the_team` | same |  | F1 |
| SH50 | Work list: root tasks, killed hidden | `sidebar-lists.ts:310` | work | same |  | D6 |
| SH51 | Work row state: On hold, Stopped, Needs input/review, "n of m done", state word | `sidebar-lists.ts:315` | work; test `sidebar_lists_tests::a_paused_task_reads_its_pause_in_the_work_list` | same |  | D6 |
| SH52 | Work order: new, needs you, rest, done | `sidebar-lists.ts:347` | work | same |  | D6 |
| SH53 | Work My order: by position, archived muted below | `sidebar-lists.ts:61` | work-order | same |  | D3 |
| SH54 | Drag a task reorders and saves | `Sidebar.tsx:750` | work-drag; test `sidebar_lists_tests::dragging_keeps_gaps_for_hidden_teams_and_only_writes_changed_positions` | same | Same browser default as SH38 (Sidebar.tsx:1107). See SH79 for the ghost. | B21 |
| SH55 | Work Archived fold | `Sidebar.tsx:1087` | work-archived, work-archived-open | same |  | D8 |
| SH56 | Archive a done task from its row | `Sidebar.tsx:723` | test `sidebar_tests::archiving_work_marks_nothing_read_and_reads_the_tasks_again` | same |  | D8 |
| SH57 | Empty Work words; empty for one team | `Sidebar.tsx:510` | work-empty-team; test `sidebar_tests::a_team_with_nothing_says_so_and_one_with_only_archived_is_caught_up` | same |  | E6 |
| SH58 | Knowledge Inbox: others' drafts "Publish?" first | `sidebar-lists.ts:351` | knowledge; test `sidebar_lists_tests::drafts_of_others_come_first_then_what_was_edited` | same |  | E3 |
| SH59 | Knowledge Inbox: "Edited by X" rows with team | `sidebar-lists.ts:377` | knowledge; test `sidebar_knowledge_tests::inbox_lists_others_drafts_and_unread_edits_over_the_library` | same |  | E3 |
| SH60 | Mark seen button on a new row | `Sidebar.tsx:1141` | knowledge-hover-row; test `sidebar_knowledge_tests::mark_seen_sends_only_unread_notifications_for_that_document` | same |  | F33 |
| SH61 | Library fold with count; opens by itself when Inbox empty or open doc not in it | `Sidebar.tsx:1153` | knowledge-library; test `sidebar_knowledge_tests::library_fold_follows_every_rule_of_inbox_bare_address_section_and_writing` | same |  | F33 |
| SH62 | Tree: team spaces at top with two-heads mark and "space" | `sidebar-lists.ts:420` | knowledge-tree; test `sidebar_knowledge_tests::the_tree_has_a_space_per_team_and_says_what_each_row_is` | same |  | B25 |
| SH63 | Tree: fold/unfold chevron, child count when folded | `Sidebar.tsx:345` | knowledge-tree-unfolded | same |  | B25 |
| SH64 | Every space and the path to the open doc start unfolded | `Sidebar.tsx:607` | knowledge-tree-deep; test `sidebar_knowledge_tests::the_way_to_the_open_document_and_every_space_unfold_when_the_address_changes` | same |  | B16 |
| SH65 | Tree: app and draft notes | `sidebar-lists.ts:411` | knowledge-tree; test `sidebar_lists_tests::a_document_says_in_the_tree_that_it_is_an_app_or_a_draft` | same |  | E4 |
| SH66 | Tree: order by position then title | `sidebar-lists.ts:421` | knowledge-tree | same |  | B25 |
| SH67 | Tree: document icon or emoji; click opens picker | `Sidebar.tsx:363` | knowledge-icons; click a document icon in the tree in both apps | same |  | E39 |
| SH68 | Icon picker: 16 choices, chosen one pressed, saves | `Sidebar.tsx:394` | knowledge-icons; test `sidebar_knowledge_tests::an_icon_is_picked_under_its_row_and_saved_at_once` | same |  | E39 |
| SH69 | Tree + makes an untitled draft inside, opens it | `Sidebar.tsx:792` | knowledge-hover-add; test `sidebar_knowledge_tests::plus_makes_an_untitled_document_in_the_row_and_opens_it` | same |  | E12 |
| SH70 | Tree + shows on hover, named "New document in X" | `Sidebar.tsx:387` | knowledge-hover-add | same |  | E12 |
| SH71 | Empty space shows its row | `Sidebar.tsx:779` | knowledge-empty-space | same |  | E4 |
| SH72 | No teams: "No documents yet." | `Sidebar.tsx:781` | test `sidebar_knowledge_tests::without_teams_the_tree_says_there_are_no_documents` | same |  | E4 |
| SH73 | You row: initials, "You", "N waiting for you", marked on your page | `Sidebar.tsx:1175` | conversations; test `sidebar_tests::the_footer_opens_your_page_and_back_and_forward_keep_the_address` | same |  | B14 |
| SH74 | You row tooltip | `Sidebar.tsx:1179` | test `design/nav_tests::each_part_says_what_it_is` | same |  | B14 |
| SH75 | Lists update live without reload | `useAction.ts:38` | test `sidebar_tests::a_change_reads_the_rows_again` | same |  | B36 |
| SH76 | A refused list leaves the last answer in place | `useAction.ts:42` | test `load_tests::every_refusal_shape_keeps_data_and_gives_the_same_words_as_the_old_app` | same |  | B36 |
| SH77 | Back and forward keep the place | `Sidebar.tsx:36` | test `navigation::back_and_forward_walk_the_screens_and_keep_what_was_being_written` | same |  | B9 |
| SH78 | Narrow window: sidebar and screen share 900 px | `app.css` | every narrow picture | same |  | none |
| SH83 | A window too narrow for a screen’s header | `main.ts` sets no minimum width. The browser window scrolls sideways to the last button | `a_narrow_window_scrolls_sideways_to_the_document_actions`, `pictures.sh … document-edit 600x800` | same | The frame scrolls without widening the page. At 600 px, Trials needs 808 px for Edit and 791 for Done. The draft with comments needs 996 for Publish. The plugin needs 746. The app document’s last button ends at 641 in Chromium and 649 in Rune. | none |
| SH79 | Drag image over another row | `Sidebar.tsx:189` | conversations-drag, work-drag | not tried | In My order drag one pinned thread over another, hold before dropping and compare both windows with an external camera. Repeat on two active tasks. Browser screenshots omit the ghost. | B21 |
| SH80 | Selecting words with the mouse, ⌘A | `app.css` (`user-select` off only while dragging and on pictures) | tests `design/page_tests::titles_and_facts_can_be_selected`, `work/conversation_tests::text_selection_runs_across_messages_on_the_task_page` | differs | Finding 32: one selection does not run over the whole window. | none |
| SH81 | ⇧Tab from the footer into a long sidebar list | `Sidebar.tsx` (all rows are there) | `sidebar_tests::tabbing_back_from_you_reaches_the_last_row` | differs | Finding 33. Rune’s `virtual_keep_mounted_up_to` keeps up to 200 entries available, including headings (199 pinned rows and their heading fit). On longer lists Rune chooses among mounted stops before a scroll to the bottom takes effect. Tab forwards reaches all. | none |
| SH82 | Next Tab after the focused control disappears | `Find.tsx`, `Sidebar.tsx` | `main.rs`, Rune `runtime/input/focus/keys/tab.rs` | differs | Finding 34. Try ⌘K, Escape, Tab or open the team menu, Tab, Return, Tab. Chromium reaches New conversation or Inbox respectively. After a Find choice, plugin removal or Resolve, Chromium reached Inbox, the first team member or Undo. Rune restarted at Find in all five cases. Rune’s Tab anchor needs web focus and a surviving path. There is no public setter for a lost position. Automatic rescue, a neighbour or a placeholder would take focus before Tab. | none |

## Find and Ask

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| FI1 | Overlay with Find/Ask switch, one input, esc hint | `Find.tsx:262` | find | same |  | B27 |
| FI2 | Press outside or Esc closes | `Find.tsx:258` | test `find_tests::escape_and_a_press_outside_close_it_and_going_somewhere_does_not` | same |  | B27 |
| FI3 | Input focused on open | `Find.tsx:272` | find | same |  | B27 |
| FI4 | Tab flips Find and Ask, keeps the text | `Find.tsx:233` | find-ask; test `find_ask_tests::tab_and_the_switch_keep_the_words_and_the_ask_side_says_what_return_does` | same |  | B29 |
| FI5 | Find placeholder | `Find.tsx:278` | find | same |  | B27 |
| FI6 | Ask placeholder | `Find.tsx:279` | find-ask-empty | same |  | B27 |
| FI7 | Nothing typed: "Type to find threads, tasks, documents and apps." | `Find.tsx:326` | find-empty; test `find_tests::an_empty_box_waiting_nothing_found_and_a_refusal_show_as_the_old_app_shows_them` | same |  | B27 |
| FI8 | "Ask X about “q”" row with Tab key | `Find.tsx:293` | find | same |  | B27 |
| FI9 | Hits grouped Knowledge, Apps, Conversations, Work | `find-hits.ts:79` | find; test `find_tests::it_asks_a_moment_after_typing_and_lists_the_four_groups_with_where_each_lives` | same |  | B28 |
| FI10 | Hit: title and group · team or age | `find-hits.ts:65` | find | same |  | B28 |
| FI11 | First hit selected; arrows move; hover selects | `Find.tsx:239` | find-picked; test `find_tests::arrows_stop_at_the_ends_the_pointer_picks_and_return_opens` | same |  | B29 |
| FI12 | ↵ or press opens the hit | `Find.tsx:245` | test `find_tests::arrows_stop_at_the_ends_the_pointer_picks_and_return_opens` | same |  | B29 |
| FI13 | Preview: kind, title, where, snippet with mark, "↵ open" | `Find.tsx:331` | find-picked; test `find_tests::the_found_letters_are_marked_in_their_own_case` | same |  | B27 |
| FI14 | Nothing found words | `Find.tsx:327` | find-nothing | same |  | B27 |
| FI15 | Search waits a moment after typing (150 ms) | `Find.tsx:44` | test `find_tests::it_asks_a_moment_after_typing_and_lists_the_four_groups_with_where_each_lives` | same |  | B27 |
| FI16 | An app hit opens beside its conversation or task | `find-hits.ts:62` | test `find_tests::apps_open_beside_their_page_or_alone_and_back_returns_to_the_search_origin` | same |  | B28 |
| FI17 | Footer keys in Find | `Find.tsx:362` | find | same |  | B27 |
| FI18 | Ask: "Ask" picker of agents, own oldest first, then programs | `Find.tsx:28` | find-ask-empty; test `find_ask_tests::your_oldest_named_agent_comes_first_and_retired_agents_are_left_out` | same | Both ask for a new list when Find opens. See `ask_waits_for_its_own_list_even_with_the_sidebar_loaded`. | B29 |
| FI19 | No agent to ask | `Find.tsx:165` | test `find_ask_tests::nobody_to_ask_is_said_and_return_does_nothing` | same |  | B29 |
| FI20 | Explainer "↵ asks X. The question is saved…" | `Find.tsx:352` | find-ask-empty | same |  | B27 |
| FI21 | ↵ saves the question as a thread and sends | `Find.tsx:216` | test `find_ask_tests::return_saves_the_question_as_a_thread_with_the_agent_and_sends_it` | same |  | B29 |
| FI22 | Question, "X is answering", answer, Sources with titles | `Find.tsx:96` | find-ask-asked; test `find_ask_tests::the_answer_shows_as_it_is_written_with_its_sources` | same | Waiting pictured. Test checks the question, answer replacing the waiting line, Sources and both titles. Answer layout unpictured. | B29 |
| FI23 | Answer arrives live | `Find.tsx:105` | test `find_ask_tests::the_answer_shows_as_it_is_written_with_its_sources` | same |  | B29 |
| FI24 | Follow up in the same thread; picker locked | `Find.tsx:345` | test `find_ask_tests::return_saves_the_question_as_a_thread_with_the_agent_and_sends_it`; test `find_ask_tests::a_question_in_flight_belongs_to_the_original_agent_and_box` | same |  | B27 |
| FI25 | ⌘↵ opens the thread | `Find.tsx:247` | test `find_ask_tests::command_or_control_return_opens_the_thread_once_there_is_one` | same |  | B27 |
| FI26 | Press a source opens it | `Find.tsx:142` | test `find_ask_tests::a_link_in_an_answer_goes_there_and_the_box_stays` | same |  | B29 |
| FI27 | Refused ask: the server's words, thread taken back | `Find.tsx:221` | test `find_ask_tests::a_refusal_is_said_in_the_servers_words_and_a_failed_first_send_takes_the_thread_back` | same |  | B29 |
| FI28 | Footer keys in Ask, "Saved as a thread in Conversations" | `Find.tsx:373` | find-ask-asked | same |  | B27 |
| FI29 | First search pending has no empty-result message. Later searches and refusals keep the last hits | `Find.tsx:45` | test `find_tests::an_empty_box_waiting_nothing_found_and_a_refusal_show_as_the_old_app_shows_them` | same |  | none |
| FI30 | ↓ with no results leaves no selection when hits arrive until another ↓ | `Find.tsx:235` | test `find_tests::down_with_no_hits_leaves_nothing_selected_until_the_next_down` | same |  | none |
| FI31 | Hits sharing an address highlight together | `Find.tsx:301` | test `find_tests::two_rows_with_the_same_address_are_both_selected` | same |  | none |
| FI32 | Long preview scrolls independently of list and footer | `Find.tsx:327` | test `find_tests::a_long_preview_scrolls_without_moving_the_list_or_footer` | same |  | none |
| FI33 | Program gets @program on first question only, no member added | `Find.tsx:210` | test `find_ask_tests::a_program_is_named_before_the_first_question_only_and_joins_no_one` | same |  | none |
| FI34 | No problem text on create or send → “The question did not start.” or “It did not send.” | `Find.tsx:214` | test `find_ask_tests::a_refusal_is_said_in_the_servers_words_and_a_failed_first_send_takes_the_thread_back` | same |  | none |
| FI35 | A link inside the answer navigates with Ask still open | `Find.tsx:111` | test `find_ask_tests::a_link_in_an_answer_goes_there_and_the_box_stays` | same |  | none |
| FI36 | Edited answer drops old sources and looks up returning titles again | `Find.tsx:70` | test `find_ask_tests::an_edited_answer_drops_old_sources_and_reads_their_titles_again_if_they_return` | same |  | none |

## Notifications

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| NO1 | Bell opens the notifications panel; again closes | `Sidebar.tsx:827` | bell; test `sidebar_bell_tests::the_bell_lists_what_happened_newest_first_and_only_it_and_the_cross_close_it` | same |  | B15 |
| NO2 | Panel header: Notifications, Mark all read, ✕ | `Sidebar.tsx:456` | bell | same |  | D10 |
| NO3 | Row: title of the thing, age, what happened; bold while unread | `Sidebar.tsx:468` | bell | same |  | D10 |
| NO4 | Read rows look quiet | `Sidebar.tsx:480` | bell-read | same |  | D10 |
| NO5 | Empty panel words | `Sidebar.tsx:465` | bell-empty; test `sidebar_bell_tests::an_empty_list_says_so_and_the_footer_leads_to_what_you_are_told_about` | same |  | D10 |
| NO6 | Row hover | `app.css .note` | bell-hover | same |  | none |
| NO7 | Press a row: marks read, closes, goes to the thing | `Sidebar.tsx:473` | test `sidebar_bell_tests::a_row_marks_itself_read_closes_the_list_and_opens_what_it_is_about` | same |  | D10 |
| NO8 | Mark all read | `Sidebar.tsx:449` | test `sidebar_bell_tests::mark_all_read_names_every_unread_row_and_the_keyboard_reaches_it_all` | same |  | D10 |
| NO9 | Footer: "You get these for what you follow." and Change what you are told about | `Sidebar.tsx:490` | bell | same |  | B15 |
| NO10 | Change link opens your page at Start of notifications | `Sidebar.tsx:497` | test `sidebar_bell_tests::an_empty_list_says_so_and_the_footer_leads_to_what_you_are_told_about` | same |  | B15 |
| NO11 | What words: Task done, stuck, Published, Edited by, raised a review, asks, started a huddle, Mentioned you, New reply, New x, changed it | `sidebar-lists.ts:460` | bell; test `sidebar_lists_tests::note_what_covers_every_notification_kind` | same |  | B15 |
| NO12 | Opening a thing reads its notices | `Sidebar.tsx:584` | test `sidebar_bell_tests::opening_something_reads_what_you_were_told_about_it_and_what_arrives_after` | same |  | E51 |
| NO13 | Titles of things fetched, blank until known | `Sidebar.tsx:442` | bell; test `sidebar_bell_tests::titles_are_read_on_each_opening_for_tasks_documents_and_threads` | same |  | D10 |
| NO14 | Mac banner: an agent is paused (the old app has no banner for things that need you; runner stopped and update are MC18, MC19) | `applications/desktop/src/main.ts` | test `runner worker/tests/notices`; test `host::gives_up_on_a_runner_that_keeps_ending` | same |  | none |
| NO15 | Press a banner opens the thing | `applications/desktop/src/main.ts` | try it in both apps | not tried | The old app sets no click handler on either of its two banners (a runner notice, “Agent runner stopped”), so macOS brings HyperIdle forward and `activate` opens a window. New: the runner and host post them under the app’s identity and handle no press; what macOS then does needs a real banner from a signed app. | none |

## First start, joining, settings

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| ST1 | First start: name, company, note, Start talking | `Start.tsx:128` | start; test `start_tests::the_first_start_page_has_the_old_words_and_nothing_focused` | same |  | J44 |
| ST2 | "No agent program is ready…" hint | `Start.tsx:152` | start-missing | same | The old test is against undefined. The initial value is null, so the hint already shows on the first frame. | J44 |
| ST3 | Both fields needed words | `Start.tsx:115` | test `start_tests::return_in_a_field_starts_nothing_and_missing_names_are_refused` | same |  | J44 |
| ST4 | Start creates you, team, first conversation with "@claude " | `Start.tsx:120` | test `start_tests::start_talking_sends_the_trimmed_names_once_and_shows_what_was_refused`; test `conversation/new_tests::a_first_start_lands_in_its_conversation_with_an_agent_offered` | same |  | J44 |
| ST5 | Refused start words | `Start.tsx:123` | test `start_tests::start_talking_sends_the_trimmed_names_once_and_shows_what_was_refused` | same |  | J44 |
| ST6 | Join a shared workspace instead | `Start.tsx:167` | start-join; test `start_tests::the_join_page_goes_and_comes_back_keeping_the_names` | same |  | J44 |
| ST7 | Join: server address, note, Sign in and join, back link | `Start.tsx:65` | start-join | same |  | B39 |
| ST8 | "Give the server's address." | `Start.tsx:27` | start-join-missing; test `start_tests::join_says_what_is_missing_and_refuses_what_is_no_address` | same |  | B39 |
| ST9 | Signing in… and Cancel | `Start.tsx:88` | start-join-signing-in; test `start_tests::signing_in_shows_on_the_button_and_can_be_cancelled` | same |  | B39 |
| ST10 | Server refusal words | `Start.tsx:40` | start-join-problem; test `start_tests::what_a_server_answers_is_said_on_the_join_page` | same |  | B39 |
| ST11 | New server asks to name the company | `Start.tsx:34` | test `start_tests::a_new_server_asks_for_the_company_on_the_same_sign_in` | same |  | B39 |
| ST12 | Browser sign-in and reopening as you | `applications/desktop/src/sign-in.ts` | test `start_tests::a_successful_sign_in_keeps_the_key_for_the_matching_person_and_team` | same |  | none |
| ST13 | Looks and This app settings on your page: see N | `People.tsx:1133` | person-me-box | same |  | F10 |

## Conversations

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| CO1 | Header: Thread chip, title (full on hover), buttons | `Thread.tsx:556` | conversation-trial-end; test `reader/tests::the_header_pins_and_archives_and_stays_on_the_conversation` | same |  | C50 |
| CO2 | Long title cut in one line | `Thread.tsx:558` | thread-head-long-title; test `reader/tests::a_long_title_is_cut_to_one_line_and_told_in_full_when_pointed_at` | same |  | D63 |
| CO3 | Pin / Pinned button | `Thread.tsx:561` | thread-head-pinned; test `reader/tests::the_header_pins_and_archives_and_stays_on_the_conversation` | same |  | D63 |
| CO4 | Archive only when nothing was said; Unarchive when archived | `Thread.tsx:569` | thread-head-archived; test `reader/tests::archive_is_hidden_while_something_waits_for_an_answer` | same |  | C4 |
| CO5 | Header button hover | `app.css .btn` | thread-head-hover | same |  | none |
| CO6 | Header button keyboard focus ring | `app.css` | thread-head-focus; test `reader/tests::tab_never_stops_on_the_message_list_itself` | same |  | none |
| CO7 | Refused pin/archive says why above the box | `Thread.tsx:538` | test `reader/tests::a_refused_pin_or_archive_says_why_above_the_composer` | same |  | D69 |
| CO8 | Thread loading: header only | `Thread.tsx:559` | test `reader/tests::before_the_first_answer_there_is_the_chip_and_no_buttons` | same |  | D63 |
| CO9 | Thread failed: "This thread did not load.", why, Try again | `Thread.tsx:522` | failed-conversation; test `reader/tests::a_conversation_that_did_not_load_says_why_and_tries_again` | same |  | C56 |
| CO10 | Try again says "Tried again just now." | `Failed.tsx:23` | test `reader/tests::a_conversation_that_did_not_load_says_why_and_tries_again` | same |  | C3 |
| CO11 | Huddle button: desktop, other people, none live | `Thread.tsx:400` | huddle-button; test `reader/tests::huddle_is_offered_only_with_another_person_in_the_conversation` | same |  | C57 |
| CO12 | Huddle strip: In huddle, Mute/Unmute, Leave | `Thread.tsx:583` | huddle-strip; test `huddle/tests::starting_joins_on_the_server_shows_the_strip_and_then_waits_for_the_microphone` | same |  | C21 |
| CO13 | Huddle strip waiting for microphone | `Thread.tsx:586` | huddle-waiting; test `huddle/tests::starting_joins_on_the_server_shows_the_strip_and_then_waits_for_the_microphone` | same |  | C4 |
| CO14 | Strip muted | `Thread.tsx:588` | huddle-muted; test `huddle/tests::mute_is_accented_stays_within_the_call_and_is_off_again_in_the_next` | same |  | C4 |
| CO15 | Banner "X started a huddle" with Join | `Thread.tsx:596` | huddle-others; test `huddle/tests::another_persons_huddle_is_named_and_joining_offers_once_the_microphone_opens` | same |  | C4 |
| CO16 | Huddle problem line (refused microphone) | `Thread.tsx:609` | huddle-refused; test `huddle/tests::a_microphone_that_does_not_open_leaves_the_huddle_and_says_why` | same |  | C14 |
| CO17 | Running agent banner "is working on this" with Stop | `Thread.tsx:611` | working-running; test `reader/tests/banners::a_running_agent_is_named_above_the_messages_with_stop` | same |  | C14 |
| CO18 | Banner "waiting for an answer" | `thread-timeline.ts:227` | working-asked; test `reader/tests/banners::an_open_question_waits_for_an_answer` | same |  | C49 |
| CO19 | Banner "waiting for your review" / "for X's review" | `thread-timeline.ts:229` | working-yours, working-theirs; test `reader/tests/banners::an_open_review_for_someone_else_names_them` | same |  | C49 |
| CO20 | Queued banner "is waiting to work on this" | `thread-page.ts:95` | working-queued; test `reader/tests/banners::a_mentioned_run_with_a_runner_gives_no_why_and_the_queue_comes_first` | same |  | D69 |
| CO21 | Waiting banner, no runner connected words | `thread-page.ts:81` | working-no-runner; test `reader/tests/banners::a_mentioned_run_with_no_runner_says_why_before_anything_else` | same |  | C50 |
| CO22 | Waiting for X to respond | `thread-page.ts:97` | test `reader/tests/banners::a_named_agent_that_is_no_run_is_waited_for_with_no_why` | same |  | D69 |
| CO23 | Long agent name in banner | `Thread.tsx:613` | working-long-name | same |  | C14 |
| CO24 | Stop refused says why | `Thread.tsx:437` | working-stop-refused; test `reader/tests/banners::a_refused_stop_says_why_above_the_composer_and_keeps_the_banner` | same |  | C57 |
| CO25 | Stop stops the run | `Thread.tsx:434` | test `reader/tests/banners::stop_is_sent_once_and_the_list_is_read_again` | same |  | C57 |
| CO26 | Opens at newest message and follows new blocks; a message that joins the last block does not scroll | `Thread.tsx:505` | conversation-messages; test `reader/tests::a_conversation_opens_at_its_newest_message_and_follows_new_ones` | same |  | C2 |
| CO27 | Scrolled to middle / earlier / top | `Thread.tsx:622` | conversation-messages-middle, conversation-messages-earlier, conversation-messages-top; test `reader/tests::a_long_conversation_opens_at_its_newest_message_and_keeps_every_message_accessible` | same |  | C14 |
| CO28 | Messages from one sender within 5 min share name and time | `thread-timeline.ts:143` | conversation-messages; test `timeline/tests::a_block_holds_messages_at_most_five_minutes_apart` | same |  | C14 |
| CO29 | Time: clock today, "yesterday 14:00", weekday, date | `thread-timeline.ts:201` | conversation-messages-top; test `timeline/tests::a_message_today_shows_its_time_and_an_older_one_names_its_day` | same |  | D69 |
| CO30 | Name and avatar of an agent open its page; a person's don't | `Thread.tsx:419` | test `reader/tests::the_name_and_avatar_of_agents_open_their_page_and_people_are_not_pressable` | same |  | C57 |
| CO31 | Avatars: person, agent, program looks | `Msg.tsx:11` | conversation-messages | same |  | A74 |
| CO32 | Run sender words after name (discipline, ended) | `senders.ts` | conversation-messages | same |  | none |
| CO33 | Anchor "on <spot>" beside time | `Thread.tsx:675` | conversation-ten-days | same |  | D64 |
| CO34 | Removed message: "This message was removed." | `Thread.tsx:235` | test `reader/tests/banners::deleted_messages_are_skipped_while_redacted_and_huddle_rows_stay_in_order` | same |  | D65 |
| CO35 | Deleted messages hidden | `thread-page.ts:48` | test `reader/tests/banners::deleted_messages_are_skipped_while_redacted_and_huddle_rows_stay_in_order` and deletedAt filter in `timeline.rs` | same |  | C18 |
| CO36 | Bold, italic, code, mention, list, quote | `rich-text.ts:80` | conversation-messages; test `design/content_tests::dash_lines_make_one_list_angle_lines_a_quote_blank_lines_nothing` | same |  | A102 |
| CO37 | Link to app page opens inside; web link opens outside | `RichText.tsx:19` | test `reader/tests::links_in_a_message_open_what_they_name` | same |  | C36 |
| CO38 | HTML message shows as app card | `Thread.tsx:268` | conversation-cards-4; test `reader/tests/cards::an_app_message_is_a_card_read_from_its_page_that_opens_the_pane` | same |  | C12 |
| CO39 | Question card: Needs input/Stuck chip, title, why, options | `Thread.tsx:64` | conversation-cards; test `reader/tests/cards::a_question_says_who_is_stuck_and_marks_what_was_chosen` | same |  | C14 |
| CO40 | Press an option answers; card shows "chosen by X"; disabled for asker | `Thread.tsx:92` | conversation-cards-2; test `reader/tests/cards::picking_an_option_answers_in_place` | same |  | D66 |
| CO41 | Answered card | `Thread.tsx:80` | conversation-cards-2; test `reader/tests/cards::a_question_says_who_is_stuck_and_marks_what_was_chosen` | same |  | C14 |
| CO42 | Answer and verdict events "X went with Y", "approved Z" | `thread-timeline.ts:180` | conversation-cards-3; test `timeline/tests::close_messages_group_and_a_task_answers_and_verdicts_stand_where_they_happened` | same |  | none |
| CO43 | Review card: Review chip, title, first reasoning line, files changed | `Thread.tsx:172` | conversation-cards-3; test `reader/tests/cards::a_review_says_where_it_stands_and_who_it_waits_for` | same |  | C13 |
| CO44 | Review card state: Needs review / Approved / Rejected / reviewer "told HH:MM" | `Thread.tsx:176` | conversation-cards-4; test `reader/tests/cards::a_review_says_where_it_stands_and_who_it_waits_for` | same |  | C13 |
| CO45 | Review card thumbnail of preview | `Thread.tsx:200` | conversation-cards-5 | differs | Finding 6 (accepted): words inside the small page preview are a little narrower (about 11 px over a 330 px line): two web engines. | C13 |
| CO46 | Review card Look at it, verdict note | `Thread.tsx:209` | conversation-cards-3; test `reader/tests/cards::the_cards_are_reached_by_tab_and_pressed_by_return_or_space` | same |  | C13 |
| CO47 | Card handed-off task: title, owner, state dot, Open › | `Thread.tsx:38` | conversation-task-thread; test `reader/tests/cards::tasks_stand_where_they_were_started_and_open_their_page` | same |  | none |
| CO48 | Task state words with review count | `thread-timeline.ts:185` | conversation-task-thread; test `timeline/tests::a_tasks_state_reads_as_on_the_old_page` | same |  | none |
| CO49 | Made card for documents and apps made here | `Apps.tsx` | conversation-cards-6; test `reader/tests/cards::what_was_made_here_stands_where_it_was_made_and_opens` | same |  | none |
| CO50 | Huddle fold "Huddle · names · 12m/live" | `thread-timeline.ts:214` | huddle-ended; test `reader/tests::a_huddle_is_named_by_who_was_in_it_and_how_long_it_lasted` | same |  | C49 |
| CO51 | Huddle fold opened shows its messages | `Thread.tsx:650` | huddle-ended-open; test `huddle/tests::a_huddle_folds_what_was_said_and_opens_itself_when_you_are_in_it` | same |  | D68 |
| CO52 | Live huddle unfolds when you are in it | `Thread.tsx:404` | huddle-strip; test `huddle/tests::a_huddle_folds_what_was_said_and_opens_itself_when_you_are_in_it` | same |  | C57 |
| CO53 | Problem line when send fails | `Thread.tsx:661` | box-refused; test `reader/tests::refused_send_with_not_found_keeps_typed_words_and_shows_problem` | same |  | C47 |
| CO54 | First start thread opens with "@claude " typed | `Thread.tsx:668` | test `conversation/new_tests::a_first_start_lands_in_its_conversation_with_an_agent_offered` | same |  | C47 |
| CO55 | New conversation page: header, "not sent yet", explainer | `Thread.tsx:689` | new-conversation | same |  | none |
| CO56 | New conversation for a team: "in X" and words | `Thread.tsx:694` | new-conversation-team; test `conversation/new_tests::a_teams_page_starts_it_in_that_team` | same |  | none |
| CO57 | New conversation opens with picker | `Thread.tsx:702` | new-conversation; test `conversation/new_tests::a_new_conversation_starts_with_the_picker_and_its_first_message_makes_it_a_thread` | same |  | none |
| CO58 | Typed text in new conversation | `Thread.tsx:700` | new-conversation-typed | same |  | none |
| CO59 | No mention: "@mention who should be in it." | `Thread.tsx:714` | new-conversation-nobody; test `conversation/new_tests::nobody_mentioned_starts_nothing` | same |  | none |
| CO60 | First line becomes title (64 chars, first sentence) | `thread-timeline.ts:210` | new-conversation-first; test `conversation/new_tests::a_title_is_the_first_sentence_without_the_names` | same |  | D69 |
| CO61 | Refused send takes the thread back | `Thread.tsx:733` | test `conversation/new_tests::a_refused_first_message_deletes_the_conversation_and_keeps_the_text` | same |  | none |
| CO62 | After send goes to the thread | `Thread.tsx:737` | test `conversation/new_tests::a_new_conversation_starts_with_the_picker_and_its_first_message_makes_it_a_thread` | same |  | none |
| CO63 | Unknown team says it could not be found | `Thread.tsx:708` | test `conversation/new_tests::an_unknown_team_and_a_team_not_yet_read_say_so` | same |  | none |
| CO64 | Archived conversation reopened by replying (server) | `Thread.tsx:560` | server test `tests/messages.rs` (a new message opens a resolved conversation) | same |  | C15 |

## Messages and message box

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| BX1 | Box: one-line grows with text; placeholder Reply, or @someone… | `Composer.tsx:176` | box-empty | same |  | C40 |
| BX2 | Typed: Send enabled | `Composer.tsx:212` | box-typed | same |  | none |
| BX3 | Long text grows, then scrolls | `Composer.tsx:178` | box-long; box-refused | same |  | C43 |
| BX4 | Format bar: bold, italic, code, link, list, quote, mention | `FormatBar.tsx:16` | box-empty | same |  | A79 |
| BX5 | Format button wraps selection / line | `rich-text.ts:92` | test `design/page_tests::each_button_writes_what_rich_text_ts_writes` | same |  | C34 |
| BX6 | ↵ sends, ⇧↵ new line | `Composer.tsx:215` | test `composer_tests::shift_return_starts_a_line_and_the_picker_follows_the_caret` | same |  | A83 |
| BX7 | Refused message stays in the box, words shown | `Composer.tsx:145` | box-refused; test `reader/tests::refused_send_with_not_found_keeps_typed_words_and_shows_problem` | same |  | A83 |
| BX8 | While sending the button is off | `Composer.tsx:212` | test `composer_tests::a_message_on_its_way_leaves_the_box_as_it_was_but_for_send` | same |  | none |
| BX9 | @ opens picker with head, people and agents | `Composer.tsx:160` | box-picker; test `composer_tests::a_bare_at_offers_everyone_over_the_box_with_what_they_do` | same |  | C38 |
| BX10 | Picker filters: exact, starts, contains | `mentionables.ts:87` | box-picker-filtered; test `composer/mention::exact_names_lead_then_prefixes_then_names_containing_it` | same |  | C42 |
| BX11 | Picker row: avatar, name, what, load | `MentionPicker.tsx:43` | mention-picker; test `composer/mention::agents_and_people_are_one_list_with_whose_their_craft_and_their_load` | same |  | C41 |
| BX12 | Picker keys ↑↓ ↵/Tab esc with foot | `MentionPicker.tsx:66` | box-picker; test `composer_tests::arrows_go_round_and_return_and_tab_put_the_name_at_the_caret` | same |  | C41 |
| BX13 | Esc keeps the text, closes picker for that @ | `Composer.tsx:185` | test `composer_tests::picker_escape_reopen_keys_shrinking_list_selection_and_unloaded_people` | same |  | A83 |
| BX14 | Picker row chosen by press | `Composer.tsx:152` | test `composer_tests::a_click_picks_and_the_box_keeps_the_keyboard` | same |  | C61 |
| BX15 | Programs @claude, @codex "Starts a new run" | `mentionables.ts:54` | box-picker; test `composer/mention::programs_are_offered_unless_a_named_agent_answers_to_the_name` | same |  | C41 |
| BX16 | Unsent text kept? (none in old: gone on leaving) | `Composer.tsx:42` | test `conversation/new_tests::leaving_throws_away_what_was_typed` | differs | Accepted (C46 of `c-conversation.md`): old loses the text on leaving a thread; new keeps a draft per thread on disk. The new-conversation box drops it, as old. | A83 |
| BX17 | Record button (desktop) | `Composer.tsx:206` | box-record | same |  | none |
| BX18 | Recording: Stop, box read-only, words arrive at cursor | `Composer.tsx:104` | box-recording; test `composer/speech::spoken_words_get_the_spaces_around_them`; test `composer/speech::full_ui_flow_blocks_edits_ime_send_and_huddle_overlap` | same |  | C33, C40, C61 |
| BX19 | Record off during huddle, with title | `Composer.tsx:203` | huddle-strip; test `huddle/tests::in_a_huddle_record_is_off_and_a_recording_under_way_stops` | same |  | none |
| BX20 | Speech problem line | `Composer.tsx:118` | test `composer/speech::blank_error_message_falls_back_to_generic_failure` | same |  | C45 |
| BX21 | Leaving the thread stops the microphone | `Composer.tsx:66` | test `composer/speech::partial_saves_without_sending_and_switch_ends_capture` | same |  | A83 |
| BX22 | Cursor, selection, undo, clipboard in the box | `Composer.tsx:176` | `composer_tests::box_and_picker::keys_do_in_the_box_what_they_did_in_the_old_one` (510 presses and 66 flows from `tools/parity/record-box.mjs`) | differs | Recorded text, sends, picker and focus match, but for undo, a word’s keys at a line’s edge, Control+O and Control+T, which act as in a Mac text field. Home/End follow wrapped lines, Shift reaches the ends of the text. Ctrl+K opens Find, Ctrl+O opens a line, ⌘⌦ does nothing and Ctrl+Y restores the text removed by ⌘⌫. Caret and selection exceptions in `DIFFERS` cover drawn columns, ⇧⌥↑↓, moving across a selection and undo after formatting. A long jump centres the old line, while native scrolls just enough. With `Input.imeSetComposition` and Return (229, isComposing), Chrome sent にほん. Native does not send. Copy and cut targeted the selection in intercepted Chrome events and native clipboard requests. System clipboard and physical IME untested. | C35, C43 |
| BX23 | Autofocus in new conversation | `Composer.tsx:164` | new-conversation | same |  | C61 |

## Huddles and dictation

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| HU1 | Start a huddle sends a huddle message and opens mic | `Thread.tsx:395` | test `huddle/tests::starting_joins_on_the_server_shows_the_strip_and_then_waits_for_the_microphone` | same |  | C45 |
| HU2 | Join adds you and connects to those in | `Thread.tsx:412` | test `huddle/tests::another_persons_huddle_is_named_and_joining_offers_once_the_microphone_opens` | same |  | C3 |
| HU3 | Leave stops the call and marks you left | `Thread.tsx:433` | test `huddle/tests::leaving_waits_for_the_server_before_reloading_and_malformed_roster_never_ends_a_call` | same |  | C1 |
| HU4 | Mute stops sending your sound | `Thread.tsx:437` | test `huddle/tests::mute_is_accented_stays_within_the_call_and_is_off_again_in_the_next` | same |  | C1 |
| HU5 | Call audio between people (WebRTC) | `huddle-call.ts` | `HYPERIDLE_TEST_WEBKIT=1 cargo test -p hyperidle-audio` (two call pages hear each other’s made tones); test `huddle/tests::signals_reach_the_page_only_for_this_huddle_and_from_others_and_its_own_go_out` | differs | A second offer from someone still connected replaces the old connection, so a person who leaves and rejoins before it is noticed is heard. The old app sets it on the old connection, and in Chromium no sound then passes either way. The lead accepted this difference because the silence depended on timing. Two real Macs and networks were not tried. | none |
| HU6 | Your words written down into the huddle | `huddle-call.ts` | test `huddle/tests::what_is_said_is_sent_to_the_huddles_conversation_from_anywhere_until_the_helper_fails`; test `huddle/tests::sentences_arrive_in_order_flush_before_leave_and_ignore_send_failures` | same |  | none |
| HU7 | Switching conversation keeps the call | `huddle-call.ts` | test `huddle/tests::the_call_goes_on_while_the_person_is_elsewhere` | same |  | none |
| HU8 | Mic refused words | `huddle-call.ts` | huddle-refused; test `huddle/tests::a_microphone_that_does_not_open_leaves_the_huddle_and_says_why` | same |  | none |
| HU9 | Dictation on this computer (speech helper) | `applications/desktop/src/speech.ts` | box-recording; test `composer/speech::stopping_reads_the_final_result_and_reaps_the_process` | differs | Accepted by the lead only (C61 of `c-conversation.md`): selection kept on an empty result, dictated text saved in the draft, a helper that does not stop is ended after 6 s. The helper itself was not run here. | none |
| HU10 | Mac microphone question | `applications/desktop/src/main.ts` | try it in both apps | not tried | Try on a test Mac with the microphone question not yet answered: press Record in both. | none |

## Work

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| WK1 | /work with nothing picked: "Tasks and their progress show up here." | `Work.tsx:9` | test `sidebar_tests::work_without_tasks_says_so_and_bare_knowledge_is_empty` | same |  | D2 |
| WK2 | Work list, order, rows. An invalid timestamp shows nothing. | `Sidebar.tsx:1063` | work-order, work-drag, work-team, work-empty-team, work-archived-open; test `sidebar_lists_tests::ages_step_from_now_to_a_date` | same |  | D3–D8 |

## Tasks

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| TK1 | Header: Task chip and state words | `Shift.tsx:233` | task-trials; test `work/page_tests::a_whole_task_says_where_it_stands` | same |  | D29 |
| TK2 | Loading: empty pane | `Shift.tsx:122` | both apps with `open_task` held: from the list, from another task, refused; a part with `open_thread` held; a review with its `open_thread` held | same | Same blank pane, same kept page round a part’s unread conversation, same “This task did not load.” words. A task that is gone is a refusal from the server. A link opens through the same door as the list. | D15 |
| TK3 | Failed: "This task did not load." and Try again | `Shift.tsx:111` | failed-task; test `work/page_tests::a_task_that_does_not_load_says_why_and_tries_again` | same |  | D16 |
| TK4 | A part's address leads to its task with ?part= | `Shift.tsx:108` | task-part-build; test `work/page_tests::a_part_shows_under_its_task_and_its_own_address_leads_there` | same |  | D16 |
| TK5 | Title and stand line | `Shift.tsx:240` | task-trials | same |  | D15 |
| TK6 | Stand: stopped, on hold, called off words | `task-page.ts:195` | task-box-stopped, task-box-hold; test `work/task_page_tests::the_stand_line` | same |  | D14 |
| TK7 | Stand: done "X days ago. All n parts are finished." An empty or invalid date shows no time. | `task-page.ts:203` | task-weekly; test `work/task_page_tests::a_finished_task_says_how_it_closed`; test `work/task_page_tests::ago_rounds_half_hours_half_days_and_future_times_and_no_time_is_nothing` | same |  | D14 |
| TK8 | Stand: parts done and needs/running | `task-page.ts:208` | task-trials; test `work/task_page_tests::the_tally_of_a_tasks_parts` | same |  | D14 |
| TK9 | Stand: stuck, asked a question, review, working, waits for, not started | `task-page.ts:221` | task-part-numbers; test `work/task_page_tests::the_stand_line` | same |  | D31 |
| TK10 | Need mark before stand line | `Shift.tsx:325` | task-proration | same |  | D27 |
| TK11 | Workflow line of a task started by one | `Shift.tsx:242` | task-workflow, workflow-task-note; test `work/page_tests::the_workflow_line_names_a_removed_step_and_opens_the_workflow` | same |  | D15 |
| TK12 | Description in formatted words | `Shift.tsx:469` | task-trials; test `work/page_tests::descriptions_handle_rich_text_links_blank_and_html_on_part` | same |  | D17 |
| TK13 | Description as app card | `Shift.tsx:471` | test `work/page_tests::an_app_as_a_description_opens_beside_the_task` | same |  | E44 |
| TK14 | Parts heading with tally | `Shift.tsx:247` | task-trials | same |  | D15 |
| TK15 | Graph: parts and subtasks, up to three levels | `Shift.tsx:170` | task-trials, task-part-email narrow, scrolled to the end in both; test `design/graph_tests::arrows_follow_layout_fold_pick_resize_and_both_scrolls_without_lag_or_overflow` | same | The whole pane scrolls sideways, title and box with it; the header stays. | D29 |
| TK16 | Graph mark per part: need, running avatar, ✓, ■, ◐, ○ | `Shift.tsx:581` | task-trials-marks | same |  | D29 |
| TK17 | Part words: Done, paused, "n of m done", need, "X is on it", state | `task-page.ts:139` | task-trials; test `work/task_page_tests::a_parts_chip_says_how_it_stands` | same |  | D29 |
| TK18 | Part extra: n docs, n reviews, needs inside | `Shift.tsx:559` | task-trials | same |  | D28 |
| TK19 | Subtask count chip "n ›" | `Shift.tsx:613` | task-trials | same |  | D30 |
| TK20 | Dashed arrows for waits, straight or curved | `Shift.tsx:687` | task-trials | same |  | D28 |
| TK21 | "after X" / "X comes after" when out of view | `Shift.tsx:600` | task-part-build | same |  | D30 |
| TK22 | More than 3 finished folds into "n earlier, done · Show them" | `Shift.tsx:629` | task-weekly | same |  | D29 |
| TK23 | Unfolded again | `Shift.tsx:643` | task-weekly-unfolded; test `work/parts_tests::the_parts_open_as_chips_with_what_hangs_on_them_and_pick_and_unfold` | same |  | D29 |
| TK24 | Press a part picks it, address keeps it | `Shift.tsx:576` | task-part-numbers; test `work/parts_tests::the_parts_open_as_chips_with_what_hangs_on_them_and_pick_and_unfold` | same |  | D29 |
| TK25 | Back and Forward restore the part. Opening its URL selects it | `Shift.tsx:129` | test `work/page_tests::a_part_shows_under_its_task_and_its_own_address_leads_there`; test `work/page_tests::grandchild_unknown_root_part_and_removed_part_follow_the_old_router` | same |  | D15 |
| TK26 | Crumbs "The whole task › … › part" | `Shift.tsx:250` | task-part-build | same |  | D27 |
| TK27 | Picked part: title, stand, description | `Shift.tsx:268` | task-part-numbers | same |  | none |
| TK28 | Decisions and assumptions with tally, marks, kinds | `Loop.tsx:41` | task-part-build-marks | same |  | A85 |
| TK29 | Done when with tally, marks, "Checks itself"/"A person reviews" | `Loop.tsx:88` | task-part-build-marks, task-part-build-below | same |  | D25 |
| TK30 | Ids stripped from "how" text | `Loop.tsx:143` | test `design/content_tests::ids_are_stripped_as_the_old_pattern_stripped_them` | same |  | D25 |
| TK31 | Summary by owner, when written | `Shift.tsx:338` | task-proration | same |  | D27 |
| TK32 | No summary words | `Shift.tsx:363` | task-part-picker | same |  | D40 |
| TK33 | Conversation heading with "also in Conversations" | `Shift.tsx:412` | task-conversation | same |  | D40 |
| TK34 | "Nothing said here yet." | `Shift.tsx:424` | task-conversation-empty; test `work/conversation_tests::nothing_said_is_said_only_of_a_thread_that_was_read` | same |  | D40 |
| TK35 | Messages, events, question answered in place | `Shift.tsx:425` | task-conversation-question, task-conversation-answered; test `work/conversation_tests::it_shows_the_blocks_and_events_and_nothing_else` | same |  | D66 |
| TK36 | Press a question in the box scrolls to it | `Shift.tsx:398` | task-conversation-asked; test `work/conversation_tests::a_question_in_the_box_brings_it_to_the_middle_of_the_page` | same |  | D40 |
| TK37 | Reply box: "Tell X something, or @someone…" | `Shift.tsx:453` | task-conversation-typed; test `work/conversation_tests::the_reply_box_asks_for_the_owner_and_sends_to_the_part` | same |  | D40 |
| TK38 | Send and refused send | `Shift.tsx:403` | test `work/conversation_tests::the_reply_box_asks_for_the_owner_and_sends_to_the_part` | same |  | D40 |
| TK39 | Right box: title and state | `Shift.tsx:952` | task-trials | same |  | D33 |
| TK40 | Follow / Following | `Shift.tsx:958` | task-trials; test `work/task_box_tests::follow_adds_and_removes_the_follow_and_reads_who_you_are_again` | same |  | D33 |
| TK41 | Archive / Unarchive on a done root task | `Shift.tsx:963` | task-weekly, task-box-archived; test `work/task_box_tests::a_finished_task_is_archived_and_back` | same |  | F59 |
| TK42 | Start again (stopped) | `Shift.tsx:973` | task-box-stopped; test `work/task_box_tests::each_button_shows_on_its_condition_in_the_old_order` | same |  | F59 |
| TK43 | Start | `Shift.tsx:982` | task-run-job; test `work/task_box_tests::each_button_shows_on_its_condition_in_the_old_order` | same |  | D24 |
| TK44 | Put on hold / Take off hold | `Shift.tsx:996` | task-box-hold; test `work/task_box_tests::each_change_sends_the_old_body_reads_the_task_again_and_says_a_refusal` | same |  | D24 |
| TK45 | Stop session | `Shift.tsx:1005` | task-box-running; test `work/task_box_tests::the_picked_part_shows_its_runs_stops_one_and_updates_when_it_ends` | same |  | D40 |
| TK46 | Stop task | `Shift.tsx:1010` | task-trials; test `work/task_box_tests::each_change_sends_the_old_body_reads_the_task_again_and_says_a_refusal` | same |  | D40 |
| TK47 | Ask for a review | `Shift.tsx:1015` | task-proration; test `work/task_box_tests::asking_for_a_review_adds_the_line_and_the_button_goes` | same |  | D40 |
| TK48 | Refused change says why under buttons | `Shift.tsx:1038` | test `work/task_box_tests::each_change_sends_the_old_body_reads_the_task_again_and_says_a_refusal` | same |  | F66 |
| TK49 | Facts: owns, Finished/Started/Not started/Starting, Came from thread, closing | `Shift.tsx:912` | task-trials, task-weekly; test `work/task_page_tests::came_from_a_conversation_that_was_there_first` | same |  | D40 |
| TK50 | Questions section with "n open" | `Shift.tsx:1059` | task-trials; test `work/task_page_tests::an_ask_found_from_several_parts_shows_once_where_it_says_it_belongs` | same |  | D31 |
| TK51 | Reviews section, opens review | `Shift.tsx:879` | task-part-build-below; test `work/task_box_tests::what_is_attached_opens_where_the_old_app_opens_it` | same |  | D39 |
| TK52 | Documents and apps show "Draft by/By X · when". An unreadable response keeps both documents and questions from the last complete read. | `Shift.tsx:887` | task-box-documents; test `work/task_box_tests::what_is_attached_is_listed_with_who_when_and_where`, `work/around::an_unreadable_answer_keeps_the_last_complete_set_of_attachments` | same |  | D39 |
| TK53 | "Show n more, made while working on its parts" / Hide | `Shift.tsx:1072` | task-box-documents; test `work/task_box_tests::problem_and_show_more_clear_or_keep_at_the_old_moments` | same |  | D31 |
| TK54 | "on <part>" link in a box row | `Shift.tsx:935` | task-trials; test `work/task_box_tests::the_part_named_after_on_is_picked` | same |  | D35 |
| TK55 | Runs list: Running, Queued, failure, notes, Ended, when | `Shift.tsx:1087` | task-box-failed, task-box-running; test `work/task_page_tests::runs_use_the_full_name_and_show_a_failure_only_for_a_failed_outcome` | same |  | F62 |
| TK56 | Box stays on screen while scrolling (sticky) | `app.css .tbox` | task-trials-below, task-part-build-below | same |  | none |
| TK57 | Long titles wrap in title and graph | `app.css` | task-long-titles (all three looks) | same |  | none |
| TK58 | Live update as the tree changes | `Shift.tsx:105` | test `work/parts_tests::a_change_to_the_parts_redraws_them_and_reads_their_counts_again` | same |  | D16 |
| TK59 | A word wider than the pane | `app.css .detail-scroll` | long web addresses at 900 and 1440 in the title, brief, chip, summary, facts box and review text | differs | Finding 29. | none |
| TK60 | Arrows scroll after a press in the page or on a part. ⌘↑ and ⌘↓ reach the ends with the pane focused | `app.css .detail-scroll`, `.rev-scroll` | old: Playwright; native: tests `design/graph_tests`, `work/parts_tests` and `review/tests::a_press_on_the_page_leaves_the_arrow_keys_with_it` | same | Task, person, team, plugin and workflow pages, a review and its wide view. | none |
| TK61 | A failed refresh replaces the task. Retry starts with finished parts folded again | `Shift.tsx:111–155` | `work/parts_tests::the_parts_open_as_chips_with_what_hangs_on_them_and_pick_and_unfold` | same |  | D16, D30 |
| TK62 | Unsent task reply on leaving a part, or a send with no answer | `Shift.tsx:266–278,403` | `work/conversation_tests::a_draft_stays_with_its_thread_and_the_conversations_page_keeps_its_own`, `lost_send_shows_retry_discard_and_answer_without_response_and_double_click` | differs | Finding 17. The owner asked for safe retries. | D40, C46 |

## Reviews

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| RV1 | Header: Thread chip back, stage "Review · stage · round n", title, sender · task | `Judge.tsx:343` | review; test `review/tests::the_header_says_the_round_who_raised_it_and_what_is_open` | same |  | D45 |
| RV2 | Loading: empty pane | `Judge.tsx:79` | test `review/tests::it_is_blank_until_the_thread_is_read` | same |  | none |
| RV3 | Failed or not in this conversation: "This review did not load." A failed refresh drops unsent pin and overall text. Retry reopens the selected pin. | `Judge.tsx:60` | failed-review; test `review/tests::a_review_that_is_not_there_or_does_not_load_says_so`; test `review/pins_tests::a_failed_refresh_unmounts_the_inputs_but_keeps_the_pin` | same |  | none |
| RV4 | Verdict area: n open | `Judge.tsx:356` | review | same |  | D45 |
| RV5 | Reject and Approve when it is yours. Until open_user succeeds, the page treats your ID as empty. | `Judge.tsx:289` | review; test `review/tests::only_its_reviewer_or_anyone_but_its_sender_decides`; test `review/tests::a_refused_profile_leaves_the_named_reviewer_unknown` | same |  | D48 |
| RV6 | "Needs review by X" when not yours | `Judge.tsx:389` | team-not-mine; test `review/tests::only_its_reviewer_or_anyone_but_its_sender_decides`; review-no-parts | same |  | D46 |
| RV7 | Approved chip with work item closed, unanswered comments | `Judge.tsx:358` | review-approved; test `review/tests::approval_says_what_stays_unanswered_and_when_the_work_item_closed` | same |  | D45 |
| RV8 | Rejected chip "sent to X" | `Judge.tsx:284` | test `review/tests::a_rejection_needs_a_reason_and_cancel_keeps_it` (reads “Rejected · sent to Builder”) | same |  | D48 |
| RV9 | Approve sends the verdict | `Judge.tsx:299` | test `review/tests::approval_says_what_stays_unanswered_and_when_the_work_item_closed` | same |  | D46 |
| RV10 | Reject dialog: why box, goes back to X, Cancel, Reject and send (off when empty) | `Judge.tsx:398` | review-reject; test `review/tests::a_rejection_needs_a_reason_and_cancel_keeps_it` | same |  | D47 |
| RV11 | Refused verdict or comment says why under header | `Judge.tsx:439` | test `review/tests::a_refusal_is_said_under_the_header` | same |  | D59 |
| RV12 | Previous round card: verdict, first sentence, questions open there | `Judge.tsx:443` | review-round-1 | same |  | D59 |
| RV13 | Press previous round opens it | `Judge.tsx:446` | review-round-1; test `review/tests::the_rounds_lead_to_each_other` | same |  | D59 |
| RV14 | Rejected box with why and next round link | `Judge.tsx:465` | review-round-1 | same |  | D59 |
| RV15 | Reasoning lines | `Judge.tsx:482` | review | same |  | D59 |
| RV16 | Changed since round n | `Judge.tsx:488` | review | same |  | D59 |
| RV17 | How this closes and Decisions above the work. Read by thread until a task is named, then follow the named task and its updates. | `Judge.tsx:497` | review; test `review/tests::the_task_follows_the_round_even_when_its_task_changes` | same |  | D59 |
| RV18 | Part bar: kind, title, More space | `Judge.tsx:511` | review-pages; test `review/tests::each_kind_of_part_shows_at_rest` | same |  | D60 |
| RV19 | Code title "+a −r" | `ReviewPart.tsx:580` | review-pages-cards; review-kinds | same |  | E47 |
| RV20 | Preview: Use it / Comment | `ReviewPart.tsx:311` | review-pages-comment; test `review/live_tests::comment_lays_a_point_over_the_page_and_escape_goes_back_to_use_it` | same |  | D53 |
| RV21 | Preview: inline page runs sealed, height follows the page, max 600 | `ReviewPart.tsx:207` | review-pages; test `review/live_tests::a_page_starts_480_tall_and_grows_to_what_it_says_up_to_600` | differs | Finding 6 (accepted): words inside the page are a few px narrower; the page’s own button looks flatter. See “Review pages in dark”. | D61 |
| RV22 | Preview: web address shows in frame | `ReviewPart.tsx:341` | review-pages-site | differs | As RV21, for a web address shown in the frame (finding 6, accepted). | D53 |
| RV23 | Comment mode: hover highlights an element, press pins it | `ReviewPart.tsx:347` | review-pages-comment; test `review/live_tests::a_pressed_element_is_commented_on_with_its_words_and_selector`; test `review/live_tests::comment_lays_a_point_over_the_page_and_escape_goes_back_to_use_it` | same | The tests inject page events and check the outline rectangle, pointer exit, Esc and the pin. Live web pointer delivery is a separate check (RV44). | D53 |
| RV24 | Comment mode on a web page pins the whole page | `ReviewPart.tsx:355` | test `review/live_tests::a_press_on_a_web_address_comments_on_the_whole_page` | same |  | D53 |
| RV25 | Escape leaves comment mode | `ReviewPart.tsx:283` | test `review/live_tests::comment_lays_a_point_over_the_page_and_escape_goes_back_to_use_it` | same |  | D50 |
| RV26 | Code: lines with numbers, +/- colours, press a line to pin | `ReviewPart.tsx:384` | review-pin-line; test `review/pins_tests::a_pressed_line_figure_and_item_each_send_their_own_spot` | same |  | D55 |
| RV27 | Code: file names when more than one | `ReviewPart.tsx:391` | review-pages-cards; review-kinds | same |  | D55 |
| RV28 | Text part: To, Subject, document text; select words to pin | `ReviewPart.tsx:421` | review-text, review-pin-range; test `review/pins_tests::a_few_words_are_quoted_and_cut_after_thirty_nine_units` | same |  | D55 |
| RV29 | Image: drag a region or click | `ReviewPart.tsx:476` | review-pin-region, review-image; test `review/pins_tests::a_drag_over_an_image_gives_the_old_region` | same |  | D54 |
| RV30 | Numbers: figures with change good/bad, press to pin | `ReviewPart.tsx:545` | review-kinds, review-pin-figure; test `review/pins_tests::a_pressed_line_figure_and_item_each_send_their_own_spot` | same |  | D57 |
| RV31 | Items: title and body, press to pin | `ReviewPart.tsx:568` | review-pin-item; test `review/pins_tests::a_pressed_line_figure_and_item_each_send_their_own_spot` | same |  | none |
| RV32 | Pins drawn at their spot: agent letters, your numbers, done muted | `ReviewPart.tsx:620` | review-pins; test `review/pins_tests::pins_stand_where_the_old_page_put_them` | same |  | E47 |
| RV33 | Removed spot: pins stack in the corner | `ReviewPart.tsx:643` | review-pin-removed; test `review/live_tests::a_pin_stands_after_its_element_and_in_the_corner_until_that_is_found` | same |  | E47 |
| RV34 | Open pin: thread with names and words, ✕ | `Judge.tsx:215` | review-pins; test `review/pins_tests::a_pin_opens_shuts_and_comes_from_the_list` | same |  | D52 |
| RV35 | New pin draft "+" and Comment box; ↵ sends, Esc closes | `Judge.tsx:549` | review-draft; test `review/pins_tests::an_empty_box_and_a_second_press_send_nothing_and_escape_closes` | same |  | D42 |
| RV36 | Reply on a pin | `Judge.tsx:197` | test `review/pins_tests::replying_sends_the_pins_own_anchor` | same |  | D52 |
| RV37 | Questions on this review: counts and rows Open/Answered/Settled | `Judge.tsx:462` | review-questions; test `review/pins_tests::questions_follow_names_answers_and_approval_across_theme_changes` | same |  | none |
| RV38 | Press a row scrolls to its pin and opens it | `Judge.tsx:171` | review-questions; test `review/pins_tests::a_pin_on_a_line_out_of_view_is_reached_from_the_list` | same |  | D58 |
| RV39 | Anything overall? box | `Judge.tsx:500` | review-words; test `review/tests::the_box_comments_on_the_whole_thing` | same |  | none |
| RV40 | More space: full width, Desktop/Tablet/Phone, Done. Done keeps the selected pin and focuses its empty input. | `Judge.tsx:287` | review-wide-page, review-wide-tablet, review-wide-phone, review-wide-site, review-wide-code, review-wide-image; test `review/live_tests::more_space_gives_one_part_the_window_at_three_widths`; test `review/pins_tests::leaving_more_space_remounts_the_open_pin_input` | differs | As RV21, at all three widths (finding 6, accepted). | D44 |
| RV41 | Review with no parts | `Judge.tsx:511` | review-no-parts | same |  | D60 |
| RV42 | Long title cut | `Judge.tsx:353` | review-long | same |  | D45 |
| RV43 | Live update when another judges | `Judge.tsx:44` | test `review/tests::it_follows_what_others_do_while_open` | same |  | none |
| RV44 | Live review page delivers pointer events | `ReviewPart.tsx:292` | review-pages-comment, `viewer/preview_tests::pointing` | not tried | The WebKit test checks a hover by coordinates. To check the real pointer open the inline review, choose Comment, hover Add a card, move off it, then press it. Check the outline appears and clears, and the pin names the button. | D53 |
| RV45 | After a successful retry, a later failure starts without “Tried again just now.” A missing reason uses “It is not in this conversation.” | `Judge.tsx:68–89`, `Failed.tsx:16–27` | `review/tests::a_review_that_is_not_there_or_does_not_load_says_so` | same |  | RV3 |

## Knowledge

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| KN1 | Knowledge lists, tree, icons, add: see A | `Sidebar.tsx:963` | knowledge | same |  | B24 |

## Documents and editor

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| DO1 | Header: Document chip, state words | `Think.tsx:842` | document-blocks | same |  | none |
| DO2 | State: Draft / Published / "Published · n followers told" | `Think.tsx:807` | document-followed; test `knowledge_tests::a_published_document_says_who_was_told` | same |  | E40 |
| DO3 | State of an archived document | `Think.tsx:815` | document-archived; test `knowledge_tests::a_stale_or_archived_document_says_so_and_can_be_published` | same |  | E28 |
| DO4 | For everyone / For discipline button | `Think.tsx:854` | document-for; test `knowledge_tests::the_list_of_who_it_is_for_names_each_discipline_once_and_saves_at_once` | same | An empty discipline leaves the name blank. Only a missing discipline says “everyone”. | E38 |
| DO5 | For menu: ticks, "agents marked X", note | `Think.tsx:133` | document-for; test `knowledge_tests::for_menu_stays_open_on_outside_click_and_escape_and_matches_case_insensitively` | same |  | E38 |
| DO6 | Follow / Following on published | `Think.tsx:871` | document-followed; test `knowledge_tests::follow_adds_and_removes_and_shows_what_it_reads_back` | same |  | E50 |
| DO7 | Edit button; "✎ Editing" mark and Done | `Think.tsx:865` | document-blocks-writing; test `writing_tests::published_documents_open_read_unless_the_address_asks` | same |  | E21 |
| DO8 | Publish button on a draft | `Think.tsx:888` | document-proposed-change; test `knowledge_tests::publish_writes_the_status_and_reads_again` | same |  | E40 |
| DO9 | Waiting for open_document after the editor loads: Document chip, no actions | `Think.tsx:934` | test `knowledge_tests::while_it_loads_only_the_chip_shows` | same |  | B8 |
| DO10 | Failed: "This document did not load." | `Think.tsx:795` | failed-document; test `knowledge_tests::a_document_that_does_not_load_says_why_and_tries_again` | same | An empty reason stays empty. A failed read closes the For menu and drops the reply box, including its unsent text. | E7 |
| DO11 | Drafts open in edit mode, published in view | `Think.tsx:588` | document-draft-writing; test `writing_tests::whether_it_opens_written_is_decided_once` | same |  | E12 |
| DO12 | New untitled: title focused, placeholder Untitled | `Think.tsx:917` | document-new; test `writing_tests::a_new_document_waits_at_its_empty_title_and_enter_goes_on_into_the_text` | same |  | E12 |
| DO13 | Title: Enter moves to the text | `Think.tsx:930` | test `writing_tests::a_new_document_waits_at_its_empty_title_and_enter_goes_on_into_the_text` | same |  | E12 |
| DO14 | Page title with emoji icon | `Think.tsx:1006` | document-trials | same |  | E39 |
| DO15 | Long title wraps | `app.css .page-title` | document-long-title | same |  | none |
| DO16 | Markdown blocks: headings, lists, checklists, quotes, code, tables, links, bold, italic | `DocEditor.tsx` | document-blocks, document-blocks-end; test `knowledge_tests::every_kind_of_block_is_drawn` | differs | Finding 3. A space takes room at a line’s end, as in the old editor. Left: where an address or a dash may break, and the last letter in a column narrower than a word. | E14 |
| DO17 | Decision rule block / tiers | `Think.tsx` | document-tiers, document-deploy-rule | same |  | none |
| DO18 | Saves itself 1.2 s after typing stops and on leaving | `Think.tsx:625` | test `writing_tests::what_is_typed_saves_itself_after_typing_stops_and_only_what_changed`; test `writing_tests::every_way_off_the_page_saves_what_was_typed` | same | Titles use JavaScript whitespace rules, including a pasted U+FEFF. | E23 |
| DO19 | Someone else saved meanwhile: stale words, text kept | `Think.tsx:586` | document-stale; test `writing_tests::a_live_change_leaves_what_is_typed_and_the_version_it_is_built_on` | same |  | E25 |
| DO20 | Refused save says why | `Think.tsx:587` | document-problem; test `writing_tests::a_save_that_is_not_made_says_why_keeps_the_text_and_is_tried_again` | same |  | E23 |
| DO21 | Block line at end "Type / for a block, @ to ask someone" | `Think.tsx:1083` | document-blocks-writing; test `writing_tools_tests::the_line_under_the_text_starts_a_new_line_at_the_end_once` | same |  | E14 |
| DO22 | Slash menu and filtering | `DocEditor.tsx` | document-slash-menu, document-slash-menu-filtered; test `writing_menu_tests::what_is_typed_after_the_slash_narrows_the_blocks_and_the_chosen_row_is_kept` | differs | Finding 3. At 600 and 700 px, going back through the card to the title can scroll the frame sideways. The menu still opens under the slash but in a different place on screen. | E16 |
| DO23 | @ picker in the text | `DocEditor.tsx` | document-mention-picker, document-mention-picker-filtered; test `writing_menu_tests::an_at_offers_everyone_but_the_programs_and_takes_a_name` | differs | Same scroll difference as DO22. The document reads members without runs separately from the sidebar. The picker excludes the current user and programs. | E20 |
| DO24 | Floating format bar, pressed piece | `Think.tsx:1106` | document-writing-pressed; test `writing_tools_tests::the_pressed_button_follows_the_caret_whether_or_not_the_text_has_the_focus` | same |  | E15 |
| DO25 | Link box "Paste or type a link…" | `Think.tsx:1146` | document-writing-link; test `writing_tools_tests::return_in_the_link_box_links_the_words_with_what_was_typed_trimmed` | same | At 600 px, focusing the box scrolls the frame 42 px right in both apps. | E19 |
| DO26 | Typing shortcuts, keys, undo, paste, clipboard | `DocEditor.tsx` | test `field_tests::copy_cut_paste_undo_and_redo` | differs | Cells are picked as in the old editor. Left: ⇧ and an arrow across a table’s edge in words (`editor.md`), and the exceptions in DO51, DO76 and DO77. | none |
| DO27 | Do block handles move blocks? | `DocEditor.tsx` | a drag from the ⠿ handle tried in both apps | same | Neither app moves a block. A drag from the handle is DO82. | none |
| DO28 | Select words shows Comment button | `Think.tsx:1055` | comments-picked; test `margin_tests::picked_words_get_their_own_button_and_a_dragged_end_changes_what_is_covered` | same |  | E30 |
| DO29 | Hover a block shows comment bubble | `Think.tsx:1066` | comments-new; test `margin_tests::the_button_stands_level_with_the_block_under_the_pointer_and_stays_there` | same |  | E30 |
| DO30 | New comment box with note, Comment, Cancel, ⌘↵ | `Think.tsx:1016` | comments-picked-writing, comments-open-writing; test `margin_tests::the_button_opens_a_box_for_the_whole_block_which_only_cancel_or_escape_give_up` | same |  | E30 |
| DO31 | Comment waiting in margin: avatars, n comments, last | `Think.tsx:450` | comments-waiting | same |  | E29 |
| DO32 | Comment waiting while writing | `Think.tsx:450` | comments-waiting-writing | same |  | E29 |
| DO33 | Resting cards sit level with their lines without overlap (growing change card in DO46) | `Think.tsx:736` | comments-near; test `margin_tests::each_comment_waits_level_with_its_line_and_never_on_top_of_another` | same | Resizing alone reflows the text. A new block hover or a thread update places the cards again. | E29 |
| DO34 | Open comment: Also in Conversations, ✓ Resolve, ×, turns, reply | `Think.tsx:380` | comments-open; test `margin_tests::also_in_conversations_opens_the_documents_thread` | same | An empty thread search leaves the last messages visible. “Also in Conversations” has no destination until the thread is found again. An invalid date shows no time. | E29 |
| DO35 | Long reply box | `Think.tsx:289` | comments-reply-long, test `margin_tests::a_reply_that_grows_past_the_bottom_of_the_page_stays_under_its_caret` | same | Both scroll until the caret’s font box is visible, leaving the last 3 px of the line below the window. | E29 |
| DO36 | @ picker in a comment | `Think.tsx:257` | comments-new-picker, comments-reply-picker; test `margin_tests::an_at_name_offers_people_and_what_is_sent_covers_the_block` | same | Uses the same member list as DO23, even before the sidebar loads. | E20 |
| DO37 | Send a comment/reply | `Think.tsx:666` | comments-sent; test `margin_tests::a_reply_goes_with_what_its_comment_covers_and_the_comment_stays_open` | same | Creating a thread refreshes the search even when the first message is refused. A retry uses the thread found. Each reply box can send independently. An answer for a closed box leaves a new reply in the reopened box intact. | E30 |
| DO38 | Highlight dashed/faded; open one highlighted with two ends | `Think.tsx:562` | comments-open | same |  | E29 |
| DO39 | Drag an end changes what it covers | `Think.tsx:725` | comments-grips, comments-dragged; test `margin_tests::picked_words_get_their_own_button_and_a_dragged_end_changes_what_is_covered` | same |  | E31 |
| DO40 | Click on the page sends the open comment back | `Think.tsx:759` | test `margin_tests::a_summary_or_its_underlined_words_open_the_comment_and_a_press_on_the_page_sends_it_back` | same |  | E29 |
| DO41 | Hide / Show comments | `Think.tsx:860` | comments-hidden; test `margin_tests::hide_takes_the_comments_away_and_show_brings_them_back` | same |  | E29 |
| DO42 | Resolve: receipt with Undo | `Think.tsx:1031` | comments-resolved; test `margin_tests::resolving_hides_the_comment_and_undo_brings_it_back` | same |  | E37 |
| DO43 | Comment whose text is gone | `doc-page.ts` | comments-gone; test `margin_tests::a_comment_whose_text_is_gone_stands_at_the_top` | same | With no text to anchor to, Reply keeps the words and sends neither a document save nor a message. | E34 |
| DO44 | Comment on a whole block | `Think.tsx:949` | comments-block | same |  | E30 |
| DO45 | Task handed off from a comment in the card | `Think.tsx:410` | comments-task; test `margin_tests::a_task_handed_off_shows_in_its_comment_and_opens` | same | The message and task lists update together. A refusal keeps the previous list for that read. An unreadable reply keeps both lists. | E36 |
| DO46 | Propose a change: − and + lines, Remove | `Think.tsx:278` | comments-change-new, comments-change-lines; test `margin_tests::a_new_comment_proposes_a_change_which_goes_with_or_without_words` | same |  | E32 |
| DO47 | Change box: Apply, Dismiss | `Think.tsx:173` | comments-change-lines; test `margin_tests::an_open_comment_shows_the_proposed_change_and_its_waiting_card_says_so` | same |  | E33 |
| DO48 | Applied / Dismissed by X | `Think.tsx:213` | comments-change-applied, comments-change-dismissed; test `margin_tests::applying_a_change_on_a_draft_writes_the_text_and_says_who` | same |  | E33 |
| DO49 | Reply with change | `Think.tsx:352` | comments-change-reply; test `margin_tests::a_reply_keeps_its_change_when_it_does_not_go_and_drops_it_with_the_comment` | same |  | E32 |
| DO50 | Apply when text changed: refusal words | `Think.tsx:687` | comments-change-refused; test `margin_tests::a_change_whose_text_is_gone_is_refused_and_nothing_is_written` | same |  | E34 |
| DO51 | Rule blocks picked and caret | `DocEditor.tsx` | rules-picked, rules-caret-table, rules-caret-rule, `field_tests::presses_beside_rules_and_tables_do_what_the_old_editor_does` | differs | Finding 23. Pictured cases match. `DIFFER` in `field_tests.rs` names what is left: presses between two rules alone in a quote, drags let go under a paragraph before a rule or table, drags in a document that begins and ends with a rule, ⌘↑ on cells picked by keys. | none |
| DO52 | Narrow window: margin comments | `app.css` | comments-* narrow | differs | At 600 and 700 px the text breaks to single letters. The card stays beside its words but the different breaks put it higher (finding 3). In documents of up to 32 top-level blocks with comments, Rune keeps the anchors mounted. Tab reaches the title and the offscreen card (`a_card_below_the_fold_is_reachable_when_opened_for_writing`). | none |
| DO53 | Live update when others edit | `Think.tsx:527` | test `writing_tests::a_live_change_leaves_what_is_typed_and_the_version_it_is_built_on` | same |  | E8 |
| DO54 | Stale document shows its state and Publish, hides Follow | `Think.tsx:810` | test `knowledge_tests::a_stale_or_archived_document_says_so_and_can_be_published` | same |  | none |
| DO55 | For menu stays open on outside click and Esc | `Think.tsx:90` | test `knowledge_tests::for_menu_stays_open_on_outside_click_and_escape_and_matches_case_insensitively` | same |  | E38 |
| DO56 | Setting For while editing saves the discipline alone | `Think.tsx:938` | test `writing_tests::for_pick_while_editing_sends_only_discipline_and_advances_version` | same |  | E38 |
| DO57 | Follow refused → read user again without a banner | `Think.tsx:713` | test `knowledge_tests::follow_failure_reloads_user_without_showing_a_problem_banner` | same |  | E50 |
| DO58 | Publish saves first. Refused save leaves editing open | `Think.tsx:725` | test `writing_tests::publish_saves_first_and_a_failed_save_publishes_nothing` | same |  | E40 |
| DO59 | No save error text → “That did not save.” | `Think.tsx:587` | test `knowledge_tests::a_change_the_server_does_not_make_says_why` | same |  | E23 |
| DO60 | Block picker arrows wrap. Tab or Return takes the row | `DocEditor.tsx:289` | test `writing_menu_tests::the_arrows_go_round_and_return_and_tab_take_the_chosen_row_whatever_is_held` | same |  | E16 |
| DO61 | Esc dismisses the menu at that position only | `DocEditor.tsx:292` | test `writing_menu_tests::escape_closes_it_for_that_place_only` | same |  | E16 |
| DO62 | Esc or empty address closes link box without linking | `Think.tsx:1146` | test `writing_tools_tests::the_box_closes_without_a_change_on_nothing_escape_leaving_or_another_button` | same |  | E19 |
| DO63 | New comment survives page click. Esc or Cancel closes it | `Think.tsx:267` | test `margin_tests::the_button_opens_a_box_for_the_whole_block_which_only_cancel_or_escape_give_up` | same |  | E30 |
| DO64 | Hidden comments still allow a new comment and its handles | `Think.tsx:1015` | test `margin_tests::with_comments_hidden_the_new_comments_card_still_shows` | same |  | E30 |
| DO65 | Comment picker arrows, click and Return insert the name before posting | `Think.tsx:257` | test `margin_tests::the_picker_follows_arrows_and_a_press_and_shows_in_a_reply_too`; test `margin_tests::an_at_name_offers_people_and_what_is_sent_covers_the_block` | same |  | E20 |
| DO66 | Save changed document before sending anchored reply | `Think.tsx:644` | test `margin_tests::the_text_is_saved_before_a_reply_goes` | same | If the save has no readable answer the reply stays busy until closed. | E23 |
| DO67 | Unchanged proposal becomes a plain comment | `Think.tsx:216` | test `margin_tests::an_unchanged_replacement_is_sent_as_a_plain_comment` | same |  | E32 |
| DO68 | Empty replacement proposes deletion | `Think.tsx:216` | test `margin_tests::an_empty_replacement_proposes_removing_the_words` | same |  | E32 |
| DO69 | Fallback “The comment could not start.” | `Think.tsx:636` | test `margin_tests::a_thread_refused_without_words_says_the_comment_could_not_start` | same | Tried in both apps. An empty problems list shows the fallback. With no body or a dropped connection the draft stays busy until closed. | E30 |
| DO70 | Fallback “It did not send.” | `Think.tsx:668` | test `margin_tests::a_message_refused_without_words_says_it_did_not_send` | same | Tried in both apps. An empty problems list shows the fallback. With no body or a dropped connection the reply stays busy until closed. | E30 |
| DO71 | Fallback “That did not work.” | `Think.tsx:700` | test `margin_tests::a_dismissal_refused_without_words_says_it_did_not_work` | same | Tried in both apps. An empty problems list shows the fallback and refreshes the thread. With no body or a dropped connection neither happens. | E33 |
| DO72 | Refused Resolve still shows a receipt and refreshes | `Think.tsx:704` | test `margin_tests::a_refused_resolve_still_shows_its_receipt_and_reads_again` | same | Tried in both apps. An empty problems list still gives the receipt and a refresh. With no body or a dropped connection neither happens. | E37 |
| DO73 | Document still appears when people and tree reads fail | `Think.tsx:541` | test `knowledge_tests::page_still_renders_when_me_users_or_tree_fail_to_load` | same |  | none |
| DO74 | Before the lazy editor module arrives the outlet is blank | `App.tsx:66` | cold start on a document URL | differs | The old app is blank only while its own script is read from disk. The new app has no script to read, so its first frame is already DO9. Nothing to copy. | none |
| DO75 | Move a selected horizontal rule | `DocEditor.tsx` | editor.md, Gaps and spelling findings | same | A picked rule drags to another place, with the old drop line. | none |
| DO76 | Replace a selection across blocks or delete at a boundary | `DocEditor.tsx` | editor.md, Ordinary edits, run D 976 | differs | Finding 23. Backspace after a final empty code block and the drags beside blocks now match. Left: some deletes at nested list and cell boundaries (`editor.md`, Ordinary edits). 24 short cases of replacing a selection that starts in code all match. | none |
| DO77 | Marked emoji and line movement | `DocEditor.tsx` | editor.md, Ordinary edits | differs | Finding 23. In a heading starting with a URL, press ⌘B at its start and type 😀. The old editor splits the character in two and saves broken text; ours keeps the emoji, on purpose. Vertical arrows may land one letter away where line layout differs. | none |
| DO78 | Tab order and typing after redraw | `DocEditor.tsx` | `field_tests::tab_reaches_a_box_below_what_is_built_and_space_ticks_it`, `typing_on_a_box_that_the_text_takes_away_goes_nowhere_after_the_first_letter`, `tab_back_from_another_field_writes_at_the_start`, `tab_from_beside_a_table_leaves_the_text`; `pictures.sh … keys` | differs | Finding 24. Tab and ⇧Tab reach offscreen boxes from the text, the first card and the line below. Tab keeps the range for Comment while reading and writing (`shift_tab_reaches_a_box_scrolled_out_of_the_window`, `tab_keeps_the_picked_words_for_a_comment`). Chromium also stops on the page itself (`<body>`) each round and after a button goes away. Rune clears the visual highlight of read-only text when focus moves (`selection/selectable.rs`). | none |
| DO79 | Kill and restore between fields | `DocEditor.tsx` | editor.md, Gaps and spelling findings | differs | Finding 24. ⌥⌫ or ⌘⌫ in the message box, then Ctrl+Y in the document (or the other way): nothing comes across. Rune keeps its fields’ killed words in a private field of its runtime (`selection/caret.rs`, `kill_buffer`); no call reads or writes it, and the document is not a Rune field. | none |
| DO80 | Wrapped selection and spelling marks | `DocEditor.tsx` | editor.md, Gaps and spelling findings | differs | Finding 25. Chrome highlights one space width past the end of a wrapped line, and a few px past the end of a block the selection goes on from. The UI library’s highlight stops at the text’s end: its side padding is the same on both sides, and where a line wraps is not known when the page is built. Dots start at the same place in the pictures taken. | E54 |
| DO81 | Screen reader letter positions and labels | `DocEditor.tsx` | `field_tests::a_reader_is_told_where_each_letter_is_drawn`, E55 | differs | Finding 7. The order (cards, then the line under the text) matches. Joined emoji and accents can have zero-width boxes and mixed right-to-left text negative widths (Rune places a run’s letters left to right). Past 64 KiB Rune gives no per-letter runs (`rune-runtime-a11y` `a11y/text.rs`, `RUN_MAX_BYTES`), so boxes are its own and headings are lost. Both trees include the `⠿` handles. Chromium also includes them in heading names. Rune exposes the handles of mounted rows separately. VoiceOver itself was not exercised. | E55 |
| DO82 | Dragging from the ⠿ handle or into the margin | `app.css:2172` | tried in both apps | same | A drag from the handle picks text from the block’s start. Dragging from the text into a waiting card ends at the same place and shows the Comment button in both. | none |

## Apps in documents

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| AP1 | Document that is an app: App chip, title, state | `Think.tsx:835` | document-app | same | App chip, title and state match. The app’s own page cannot be pictured (blank or black). | E43 |
| AP2 | App edit: page source, "✎ Editing the page", Done, Publish | `Think.tsx:838` | document-app-edit; test `writing_tests::an_apps_page_is_written_in_its_box_and_saved_only_on_done` | same |  | E43 |
| AP3 | App card in a message or task description | `Apps.tsx` | conversation-cards-4; test `reader/tests/cards::an_app_message_is_a_card_read_from_its_page_that_opens_the_pane` | same |  | none |
| AP4 | App opens beside the screen (?app=) | `App.tsx:43` | conversation-app-beside; test `pane_tests::the_address_opens_the_pane_and_close_takes_only_it_away` | same | An empty or missing refusal message leaves the previous app running. Empty HTML in a task or message leaves an empty heading and no frame. | B2 |
| AP5 | Apps run sealed: no access to the app or network | `app-frame.ts` | tests `viewer links_tests::sealed_connections`, `preview_tests::hostile` (read, not run here) | same |  | none |
| AP6 | Publish sends source and status together. Navigating away discards unsaved source | `Think.tsx:816` | test `writing_tests::an_apps_publish_sends_page_and_state_at_once_and_leaving_drops_the_page` | same |  | none |

## People and agents

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| PE1 | Header: Person/Agent chip and "what" | `People.tsx:901` | person-maya | same |  | F30 |
| PE2 | Loading: empty pane | `People.tsx:488` | person-maya; both apps with open_user held; test `people/page_tests::your_page_opened_by_your_name_and_as_you_are_two_pages` | same | Both blank from the list, from a message, between people and on Back. As old, `/people/me` and your own name are two pages: going from one to the other starts over. | F23 |
| PE3 | Failed: "This page did not load." | `People.tsx:477` | failed-person; test `people/page_tests::a_page_that_does_not_load_says_so_and_a_failed_reread_keeps_what_is_shown` | same |  | F23 |
| PE4 | A run's address: "Runs appear on tasks and in conversations." with Folders | `People.tsx:496` | person-run, person-run-folders, person-run-hover; test `people/page_tests::a_run_only_says_where_runs_are_seen` | same |  | F23 |
| PE5 | Crumbs team › owner › name | `People.tsx:908` | person-maya | same |  | F30 |
| PE6 | Title with avatar (person, agent) | `People.tsx:924` | person-maya, person-builder | same |  | F30 |
| PE7 | Agent stand: paused | `people-page.ts agentStand` | person-paused | same |  | none |
| PE8 | Agent stand: new, no instructions | `people-page.ts` | person-agent-unwritten; test `people/page_tests::an_agent_with_nothing_and_no_instructions_says_so_and_has_them_written` | same |  | none |
| PE9 | Agent stand: working on X, n in, and more | `people-page.ts` | person-working; test `page_words_tests::what_an_agent_does_now` | same |  | none |
| PE10 | Agent stand: idle, waits for answers, next run | `people-page.ts` | person-agent-idle, person-builder; test `page_words_tests::what_an_agent_does_now` | same |  | none |
| PE11 | Person stand: reviews/questions wait, nothing waits | `people-page.ts personStand` | person-me, person-nothing-waits; test `page_words_tests::what_waits_on_a_person_and_the_line_that_counts_it` | same |  | none |
| PE12 | No-instructions hint with Write its instructions | `People.tsx:931` | person-agent-unwritten; test `people/page_tests::an_agent_with_nothing_and_no_instructions_says_so_and_has_them_written` | same |  | F30 |
| PE13 | Agent "On now n" jobs with marks | `People.tsx:947` | person-working; test `page_words_tests::an_agents_list_is_its_unfinished_parts_and_what_it_finished_today` | same |  | F30 |
| PE14 | Agent empty "Nothing yet. Hand it a task…" | `People.tsx:950` | person-agent-idle | same |  | F30 |
| PE15 | "n more, done today" opens list | `People.tsx:956` | person-done-today | same |  | F17 |
| PE16 | Person "Waiting for you/X n" and "Nothing waits here." | `People.tsx:979` | person-me, person-nothing-waits; test `people/page_tests::a_persons_page_says_what_waits_for_them_and_what_they_started` | same |  | F9 |
| PE17 | Person "Started by you/X n" and empty words | `People.tsx:985` | person-me, person-maya; test `page_words_tests::what_a_person_started_with_whose_it_is_and_how_far` | same |  | F9 |
| PE18 | Job row opens task/thread; part opens with ?part= | `People.tsx:89` | test `people/page_tests::what_waits_for_you_leads_to_the_thread_it_is_answered_in` | same |  | none |
| PE19 | Job hover / focus | `app.css .nd` | person-me-hover-chip, person-me-focus-chip | same |  | none |
| PE20 | Very long lists and names | `People.tsx` | person-long; test `people/page_tests::a_large_page_is_worked_out_only_when_something_changes` | same |  | none |
| PE21 | Box: name and state Person/You/Paused/Working/Idle | `People.tsx:1000` | person-builder | same |  | F9 |
| PE22 | Open conversation (existing or new) | `People.tsx:787` | test `people/page_tests::open_conversation_takes_the_one_you_two_have_or_makes_it` | same |  | F16 |
| PE23 | Edit button (yours or your team's) | `People.tsx:1018` | person-not-mine | same |  | F27 |
| PE24 | Pause / Let it work | `People.tsx:1023` | person-paused; test `people/dialogs_tests::pausing_an_agent_and_letting_it_work_are_on_its_page` | same |  | F27 |
| PE25 | Move here | `People.tsx:1028` | person-move, person-move-hover; test `people/page_tests::an_agent_held_elsewhere_can_be_moved_here` | same |  | F12 |
| PE26 | "now lives on another computer" | `People.tsx:1049` | person-moved-away | same |  | F14 |
| PE27 | Move failed words | `people-page.ts` | person-move-failed; test `page_words_tests::the_move_here_button_and_its_refusal` | same |  | none |
| PE28 | Facts: works for, team(s), Here since, Discipline, plugin link, You last talked | `People.tsx:817` | person-builder, person-maya; test `page_words_tests::a_pages_box_says_who_they_are_and_when_you_last_talked` | same | With a team and an empty owner name, the owner stays blank. Only a missing owner falls back to the team. See `an_agents_box_says_who_it_works_for_and_who_runs_a_teams_agents`. | F26 |
| PE29 | Unassigned agent words | `people-page.ts agentAssignmentLine` | test `page_words_tests` (“Not assigned to anyone. …”) | same |  | none |
| PE30 | "Starts working when" list, always rows, Add a time or an event | `People.tsx:1081` | person-designer, person-growth; test `page_words_tests::an_agent_starts_on_two_fixed_reasons_then_its_steps` | same |  | F9 |
| PE31 | Own Notifications switches, order | `People.tsx:1090` | person-me-box; test `people/page_tests::your_box_holds_its_parts_in_the_old_order` | same |  | F13 |
| PE32 | Switch off/on saves | `People.tsx:1103` | person-me-off; test `people/page_tests::a_switch_sends_the_change_and_shows_what_the_server_then_says` | same |  | F13 |
| PE33 | Switch hover/focus | `app.css .fact-switch` | person-me-hover-switch, person-me-focus-switch | same |  | none |
| PE34 | Change what you are told about | `People.tsx:1113` | person-me-hover-change; test `people/dialogs_tests::your_address_asks_for_what_you_are_told_about` | same |  | F35 |
| PE35 | "You follow n documents…" words | `People.tsx:1117` | person-me-box; test `page_words_tests::notifications_and_follows_read_in_order` | same |  | F35 |
| PE36 | Instructions, skills, memory rows; editors words | `People.tsx:862` | person-builder; test `page_words_tests::an_agents_instructions_skills_and_memory` | same |  | F30 |
| PE37 | Person About row / "Write what agents should know about you" | `People.tsx:881` | person-me-bare | same |  | F30 |
| PE38 | Press a row opens the document (writes if unwritten) | `People.tsx:797` | test `people/page_tests::an_empty_document_opens_for_writing_without_making_another`; `people/page_tests::a_document_refused_without_words_says_it_did_not_work` | same | A refusal without words says “That did not work.”, as old. | F14 |
| PE39 | Folders: none linked, Add a folder | `People.tsx:573` | person-folders-none, person-folders-add-hover; test `people/page_tests::a_folder_is_linked_from_the_macs_question_and_unlinked` | same |  | B40 |
| PE40 | Folder rows with Remove | `People.tsx:576` | person-folders, person-folders-hover; test `people/page_tests::a_folder_is_linked_from_the_macs_question_and_unlinked` | same | Each press sends Remove, including a second press before the list refreshes. See `each_focus_and_remove_reaches_the_runner_even_before_a_reply`. | B40 |
| PE41 | Folder refused words | `People.tsx:619` | person-folders-problem; test `people/page_tests::a_link_nothing_answers_says_so` | same |  | B40 |
| PE42 | Folder button focus | `app.css` | person-folders-focus | same |  | none |
| PE43 | Folder add asks the Mac and links | `People.tsx:614` | test `people/page_tests::a_folder_is_linked_from_the_macs_question_and_unlinked` | same |  | B40 |
| PE44 | This app: where it lives, Version, Report a problem | `People.tsx:515` | person-me-box, person-me-hover-report, person-me-focus-report | same | Version number differs on purpose (releases start again at 0.1.0-rc.1). | B7 |
| PE45 | Report a problem opens GitHub with version and OS | `people-page.ts reportProblemUrl` | test `people/page_tests::report_a_problem_opens_the_old_address` | same |  | none |
| PE46 | Looks chips Light/Dark/Like this computer | `People.tsx:1139` | person-me-box | same |  | F10 |
| PE47 | Looks choice kept per Mac | `looks.ts` | test `people/page_tests::pressing_a_look_repaints_at_once_and_is_kept_for_this_workspace` | same |  | none |
| PE48 | Edit yourself/agent dialog | `Setup.tsx:418` | person-edit-me, person-edit-agent; test `people/dialogs_tests::editing_an_agent_saves_what_it_does_and_its_discipline` | same |  | F29 |
| PE49 | Dialog field focus | `app.css .in` | person-edit-focus; test `people/dialogs_tests::opening_takes_no_focus_and_tab_reaches_the_fields` | same |  | none |
| PE50 | Dialog with long values | `Setup.tsx` | person-edit-long | same |  | none |
| PE51 | Dialog: "A name, please." | `Setup.tsx:436` | test `people/dialogs_tests::a_refusal_keeps_the_dialog_and_what_was_typed` | same |  | F12 |
| PE52 | Dialog Esc / scrim / Cancel closes | `Setup.tsx:60` | test `people/dialogs_tests::escape_cancel_and_a_press_outside_close_it_and_composing_does_not` | same |  | none |
| PE53 | Edit yourself → About you opens a new document for editing | `Setup.tsx:483` | test `people/dialogs_tests::a_person_is_asked_about_themselves_in_their_own_words` | same | Checks edit_user, /knowledge/doc-new?edit and dialog closing. | none |
| PE54 | Start dialog: list with always/switches | `Setup.tsx:235` | person-agent-start | same |  | none |
| PE55 | Start dialog: add times Every day/week/month at | `Setup.tsx:265` | person-start-times; tests `people/dialogs_tests::a_time_can_be_taken_away_and_nothing_changed_sends_nothing`, `people/dialogs_tests::the_time_is_a_plain_field_read_as_typed_and_return_sends_from_a_closed_select` | same | The time is a plain field, read as typed, as old. | none |
| PE56 | Start dialog: event chips, Name, What to do | `Setup.tsx:343` | person-start-below; test `people/dialogs_tests::an_agents_reasons_are_listed_added_and_their_document_opens` | same |  | F29 |
| PE57 | Start dialog: name needed words | `Setup.tsx:205` | test `people/dialogs_tests` (“Name what these reasons make it do…”) | same |  | none |
| PE58 | Start dialog save makes workflow and opens its document | `People.tsx:1210` | test `people/dialogs_tests::an_agents_reasons_are_listed_added_and_their_document_opens` | same |  | F29 |
| PE59 | "What you are told about" dialog | `Setup.tsx:222` | person-notifications; test `people/dialogs_tests::your_address_asks_for_what_you_are_told_about` | same |  | none |
| PE60 | Live updates of jobs | `People.tsx:661` | test `people/page_tests::live_work_and_the_clock_change_the_lists_without_leaving_the_page` | same |  | F28 |
| PE61 | Edit agent → Instructions opens its document | `Setup.tsx:483` | person-edit-agent; test `people/page_tests::the_edit_dialog_leads_to_the_instructions_and_back_leads_to_the_page` | same | Written instructions open for reading, unwritten ones for writing; Back leads to the agent with the dialog closed. No Edit on someone else’s agent. | none |
| PE62 | What a screen reader says of the closed Discipline field | `Setup.tsx` (`<input list>`) | the Tab recording of person-edit-agent (`tools/parity/keys.mjs`); test `people::dialogs::tests::disciplines_in_use_are_offered_while_typing` | same | Neither says open or closed until the suggestions appear. | none |

## Teams

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| TE1 | Header Team "Its people and agents" | `People.tsx:253` | team-product | same |  | F2 |
| TE2 | Failed / "There is no team called X." | `People.tsx:211` | failed-team; test `people/team_tests::a_team_that_is_not_there_or_did_not_load_says_so` | same |  | F1 |
| TE3 | Title, "n people and m agents." and explainer | `People.tsx:259` | team-product | same |  | F2 |
| TE4 | Person row with what waits, yourself last | `People.tsx:180` | team-product; test `page_words_tests::a_team_lists_each_person_with_their_agents_you_last_and_no_runs` | same |  | F1 |
| TE5 | Agent rows under their person with stand | `People.tsx:276` | team-working; test `people/team_tests::a_team_lists_its_people_with_their_agents_its_runner_and_its_plugins` | same |  | F2 |
| TE6 | "Also here · works for the whole team" | `People.tsx:285` | team-olsen | same |  | F2 |
| TE7 | No agents words | `People.tsx:297` | team-no-agents; test `people/team_tests::a_team_without_agents_says_how_to_get_one` | same |  | F18 |
| TE8 | Team workflows section: see Q | `People.tsx:300` | team-workflows | same |  | F18 |
| TE9 | Add someone to X / Start a conversation in X | `People.tsx:301` | team-olsen-below; test `people/dialogs_tests::adding_someone_asks_who_they_work_for_and_opens_their_page` | same |  | F6 |
| TE10 | Row hover | `app.css .who` | team-hover | same |  | none |
| TE11 | Row opens page | `People.tsx:168` | test `people/team_tests::works_header_leads_to_the_team_and_back_returns` | same |  | F1 |
| TE12 | Box facts and "Runs its agents:" picker | `People.tsx:322` | team-runner-open; test `people/team_tests::in_your_team_you_say_who_runs_its_agents` | same |  | F5 |
| TE13 | Not your team: name only, refusals | `People.tsx:331` | team-not-mine; test `people/team_tests::another_teams_runner_is_only_named_and_none_is_not_mentioned`; team-not-mine | same |  | F5 |
| TE14 | Plugins section rows and "No plugin yet." | `People.tsx:360` | team-product | same |  | F7 |
| TE15 | Add a plugin | `People.tsx:396` | team-add-plugin | same |  | F1 |
| TE16 | "X is removed. Undo" | `People.tsx:364` | team-plugin-removed; test `plugins/page_tests::remove_goes_to_the_team_where_undo_switches_it_on_again` | same |  | F7 |
| TE17 | Long team | `People.tsx` | team-long; test `people/team_tests::a_large_team_is_worked_out_only_when_something_changes` | same |  | none |
| TE18 | Add someone dialog: name, what, discipline, works for | `Setup.tsx:418` | team-add-agent; test `people/dialogs_tests::adding_someone_asks_who_they_work_for_and_opens_their_page` | same |  | F29 |
| TE19 | Add dialog typed | `Setup.tsx` | team-add-typed | same |  | none |
| TE20 | Add dialog refused | `Setup.tsx:436` | team-add-problem; test `people/dialogs_tests::a_refusal_keeps_the_dialog_and_what_was_typed` | same |  | F12 |
| TE21 | Add to a team not yours: team only | `People.tsx:446` | team-add-not-mine; test `people/dialogs_tests::a_new_agent_of_the_team_has_no_owner_and_a_team_you_are_not_in_offers_only_itself` | same |  | F6 |
| TE22 | Add makes agent and opens its page | `People.tsx:448` | test `people/dialogs_tests::adding_someone_asks_who_they_work_for_and_opens_their_page` | same |  | F6 |

## Plugins

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| PL1 | Header Plugin chip and about line | `Plugins.tsx:121` | plugin-team-habits | same |  | F41 |
| PL2 | Loading: empty pane | `Plugins.tsx:96` | test `plugins/page_tests::a_page_is_blank_while_read_and_says_why_it_did_not_load` | same |  | F43 |
| PL3 | Failed / "There is no plugin x here." | `Plugins.tsx:82` | failed-plugin; test `plugins/page_tests::a_page_is_blank_while_read_and_says_why_it_did_not_load` | same | As old, the failure line starts over once a read succeeds: a later failure offers Try again anew. | F43 |
| PL4 | Crumbs team › plugin; title | `Plugins.tsx:128` | plugin-team-habits | same |  | F41 |
| PL5 | Stand: On. It added… / Off… / Not installed… | `plugin-page.ts:185` | plugin-team-habits, plugin-off, plugin-available; test `page_words_tests::a_switched_off_plugin_pauses_its_agents` | same |  | F42 |
| PL6 | Explainer words | `Plugins.tsx:140` | plugin-team-habits | same |  | F41 |
| PL7 | Agents rows with what they get; disabled when not installed | `Plugins.tsx:148` | plugin-team-habits, plugin-available; test `plugins/page_tests::an_agent_of_a_plugin_not_installed_does_not_open` | same |  | F41 |
| PL8 | "It adds no agents." | `Plugins.tsx:149` | test `plugins/page_tests` (“It adds no agents.”) | same |  | F41 |
| PL9 | Skills, Reasons to start, Services lists | `Plugins.tsx:167` | plugin-long | same |  | F42 |
| PL10 | Box: name and On/Off/Not installed | `Plugins.tsx:173` | plugin-team-habits | same |  | F42 |
| PL11 | Switch off / Switch on | `Plugins.tsx:181` | plugin-off; test `plugins/page_tests::switching_and_putting_the_version_back_send_the_press_and_read_again` | same |  | F42 |
| PL12 | Remove goes to team with Undo | `Plugins.tsx:196` | team-plugin-removed; test `plugins/page_tests::remove_goes_to_the_team_where_undo_switches_it_on_again` | same |  | F42 |
| PL13 | Install | `Plugins.tsx:210` | plugin-available; test `plugins/page_tests::install_takes_the_page_of_the_new_plugin_in_place_of_this_one` | same |  | F42 |
| PL14 | Refused change words | `Plugins.tsx:221` | test `plugins/page_tests::a_refusal_shows_every_reason_until_the_next_press_and_no_answer_changes_nothing` | same |  | F44 |
| PL15 | Facts: version, from, for team, installed by when | `Plugins.tsx:222` | plugin-team-habits, plugin-long; test `page_words_tests::where_a_plugin_came_from_who_it_is_for_and_who_installed_it` | same |  | F44 |
| PL16 | Changed by the team list and "Put the plugin's version back" | `Plugins.tsx:230` | plugin-team-habits; test `plugins/page_tests::switching_and_putting_the_version_back_send_the_press_and_read_again` | same |  | F44 |
| PL17 | "Off, or removed" words | `Plugins.tsx:259` | plugin-team-habits | same |  | F44 |
| PL18 | Add a plugin dialog: From, Where, For, hints | `Plugins.tsx:310` | team-add-plugin; test `plugins/page_tests::the_dialog_says_what_each_source_takes_and_what_is_missing` | same |  | F42 |
| PL19 | Dialog: "Say where the plugin is." | `Plugins.tsx:302` | team-add-plugin-missing; test `plugins/page_tests::the_dialog_says_what_each_source_takes_and_what_is_missing` | same |  | F42 |
| PL20 | Dialog: server refusal | `Plugins.tsx:315` | team-add-plugin-refused; test `plugins/page_tests::a_refused_add_says_why_and_a_second_press_sends_again` | same |  | F42 |
| PL21 | Add installs and opens its page | `Plugins.tsx:316` | test `plugins/page_tests::each_source_is_sent_as_typed_and_the_added_plugin_opens` | same |  | F42 |

## Workflows

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| WF1 | Team section rows: name, steps line, starts/Paused/Multiple triggers/By hand | `Workflows.tsx:123` | team-workflows; test `page_words_tests::a_teams_workflow_row_says_how_it_starts` | same |  | F55 |
| WF2 | Loading/failed "Workflows did not load." | `Workflows.tsx:102` | test `workflows/page_tests::a_list_that_does_not_load_says_so_and_can_be_tried_again` | same |  | F52 |
| WF3 | Add a workflow makes one and opens it | `Workflows.tsx:146` | test `workflows/page_tests::no_workflows_draw_no_list_and_adding_one_opens_it` | same |  | F52 |
| WF4 | "or start from an example" chips | `Workflows.tsx:169` | team-workflows-examples; test `workflows/page_tests::the_examples_open_and_close_and_each_adds_what_it_says` | same |  | F52 |
| WF5 | Row hover and focus | `app.css .wf-row` | team-workflows-hover, team-workflows-focus | same |  | none |
| WF6 | Refused add words | `Workflows.tsx:186` | team-workflows-refused; test `workflows/page_tests::a_refused_add_says_why_and_one_nothing_answers_has_its_own_words` | same |  | F52 |
| WF7 | Many / long | `app.css` | team-workflows-long | same |  | none |
| WF8 | Header Workflow chip, On/Paused | `Workflows.tsx:276` | workflow-weekly-themes, workflow-paused; test `workflows/page_tests::a_page_shows_its_team_state_and_steps` | same |  | F54 |
| WF9 | Loading: empty; failed "It is gone." | `Workflows.tsx:218` | failed-workflow; test `workflows/page_tests::a_page_is_blank_while_read_says_gone_and_can_be_tried_again` | same |  | F52 |
| WF10 | Crumb team · Workflows | `Workflows.tsx:282` | workflow-weekly-themes | same |  | F54 |
| WF11 | Name; press to edit; Save/Cancel | `Workflows.tsx:300` | workflow-naming; test `workflows/page_tests::the_name_is_changed_cancelled_and_refused` | same |  | F54 |
| WF12 | Name field focus | `app.css` | workflow-naming-focus | same |  | none |
| WF13 | Name hover | `app.css .wf-name` | workflow-hover-name | same |  | none |
| WF14 | Step rows: starts words, number, who, prompt, loop words | `Workflows.tsx:335` | workflow-weekly-themes, workflow-friday; test `page_words_tests::a_loop_a_trigger_and_the_steps_in_one_line` | same |  | none |
| WF15 | Step hover | `app.css .wf-step` | workflow-hover-step | same |  | none |
| WF16 | "Back to n when …" loop words | `workflow-page.ts loopWords` | workflow-example | same |  | none |
| WF17 | Long names and prompts | `app.css` | workflow-long | same |  | none |
| WF18 | Edit step: Starts chips | `Workflows.tsx:566` | workflow-edit-step; test `workflows/editor_tests::a_step_opens_in_place_one_at_a_time_and_drops_what_was_typed` | same |  | F56 |
| WF19 | Starts At a time: often, day, time UTC | `Workflows.tsx:620` | workflow-edit-time, workflow-edit-new-time; test `workflows/editor_tests::a_week_and_a_month_send_their_schedules_and_an_empty_time_is_not_sent` | differs | Both clip the time beside the clock. Digits, arrows, Tab and Backspace edit the parts separately. Hours and Minutes have separate labels. On the clock, Return and Space open the picker, digits do nothing and Tab moves on. Inside the picker Tab switches columns and digits do nothing. Clicking Save with the picker open sends the choice. A refusal keeps it editable. See `the_clock_button_does_not_edit_or_send_the_time` and `saving_with_the_picker_open_keeps_the_time_editable_after_refusal`. Clearing a part disables Save. Native uses two scrolling lists in place of Chromium’s picker and only supports the 24-hour format tested on this Mac. | F56 |
| WF20 | Starts After a step: which, becomes | `Workflows.tsx:590` | workflow-edit-after; test `workflows/editor_tests::a_later_step_shows_and_changes_the_state_it_waits_for` | same |  | F56 |
| WF21 | Starts event: what happens list | `Workflows.tsx:664` | workflow-edit-event, workflow-edit-event-chosen; test `workflows/editor_tests::each_event_sends_its_own_and_only_a_done_task_a_state` | same |  | F56 |
| WF22 | Starts By hand | `Workflows.tsx:570` | workflow-edit-hand | same |  | F56 |
| WF23 | Loop back step edit | `Workflows.tsx:590` | workflow-edit-loop; test `workflows/editor_tests::a_time_replaces_a_loop_and_its_mark` | same |  | F56 |
| WF24 | Who chips: programs, team agents, people | `Workflows.tsx:420` | workflow-edit-many; test `workflows/editor_tests::who_offers_the_programs_the_teams_agents_its_people_and_the_one_it_has` | same |  | F58 |
| WF25 | Prompt field and placeholder | `Workflows.tsx:688` | workflow-edit-step; test `workflows/editor_tests::a_prompt_saved_on_each_kind_of_step_keeps_its_trigger` | same |  | none |
| WF26 | Remove this step (not when others follow it) and hint | `Workflows.tsx:699` | workflow-edit-hover-remove; test `workflows/editor_tests::a_step_another_starts_after_cannot_be_removed_and_others_keep_their_schedules` | same |  | none |
| WF27 | Run it now / Save to run | `Workflows.tsx:704` | workflow-edit-save-to-run; test `workflows/editor_tests::run_it_now_needs_a_saved_step_and_says_started_beside_the_loop_words` | same |  | none |
| WF28 | Run marks "Started" | `Workflows.tsx:343` | workflow-edit-started; test `workflows/editor_tests::run_it_now_needs_a_saved_step_and_says_started_beside_the_loop_words` | same |  | none |
| WF29 | Save / Add step; disabled while saving | `Workflows.tsx:730` | workflow-edit-saving; test `workflows/editor_tests::saving_turns_everything_off_and_a_refusal_keeps_what_was_typed` | same |  | none |
| WF30 | Edit form hover, save hover, focus of chip, select, prompt, button | `app.css` | workflow-edit-hover, workflow-edit-hover-save, workflow-edit-focus-chip, workflow-edit-focus-select, workflow-edit-focus-prompt, workflow-edit-focus-button; test `workflows/editor_tests::tab_walks_the_form_and_return_presses_or_sends` | same |  | none |
| WF31 | Add a step, up to 20 | `Workflows.tsx:356` | workflow-edit-step; test `workflows/page_tests::a_step_is_not_added_past_twenty` | same |  | none |
| WF32 | Refused change words | `Workflows.tsx:369` | test `workflows/page_tests::a_refusal_and_no_answer_say_the_words_of_the_page` | same |  | none |
| WF33 | Pause it / Turn it back on | `Workflows.tsx:376` | workflow-hover-foot; test `workflows/page_tests::pausing_sends_the_change_turns_everything_off_and_shows_the_answer` | same |  | F55 |
| WF34 | Remove this workflow goes to the team | `Workflows.tsx:384` | test `workflows/page_tests::removing_leads_to_the_team_even_after_the_page_was_left` | same |  | F55 |
| WF35 | On a task: "Step n of m of X" or "A removed step of X" | `Workflows.tsx:745` | task-workflow, workflow-task-note; test `work/page_tests::the_workflow_line_names_a_removed_step_and_opens_the_workflow` | same |  | D21 |

## Menus, windows and dialogs of the Mac

| # | What it is | Old | Picture (name, test or how to try) | Today | What differs | Row in a–k |
|---|---|---|---|---|---|---|
| MC1 | Window: title bar hidden, traffic lights at 12,11, paper background | `applications/desktop/src/main.ts:668` | `main.ts:670–672` and `main.rs` titlebar and screen | same | Both hide the title bar, put the lights at (12, 11) and use the Paper canvas. Compared settings, not a photograph of the Mac controls. | B1 |
| MC2 | Window keeps size, place, maximised, full screen | `applications/desktop/src/main.ts:664` | tests `window_state::a_saved_file_is_read_back`, `window_state::a_shown_window_is_maximized_or_brought_back_as_the_old_one_was` | same |  | J3 |
| MC3 | Splash "Starting server…" / "Connecting to remote server…" with spinner | `applications/desktop/src/splash.html` | test `window_state::splash_chooses_the_old_sentence_for_local_and_shared_profiles` | same | Both centre a 28 px ring with a 2 px stroke and a 0.8 s turn, 12 px above the 13 px system text at 60% opacity. Compared `splash.html` with `design/splash.rs` and `tokens.rs`. The old page sets the sentence by script after loading. No live timing measurement. | none |
| MC4 | App menu: About, Hide, Hide others, Show all, Quit | `applications/desktop/src/app-menu.ts:50` | real menu of a running debug app, read 2026-12-28; `app-menu.ts` with Electron 43.8.7 role labels | same | Same items, order, separators and keys. | J10 |
| MC5 | Edit menu: Undo, Redo, Cut, Copy, Paste, Select all | `applications/desktop/src/app-menu.ts:62` | real menu of a running debug app, read 2026-12-28; `app-menu.ts` with Electron 43.8.7 role labels | same | Same items, order and keys, with the items macOS adds itself (AutoFill, Start Dictation, Emoji & Symbols). Enabling is AppKit’s own in both. | J11 |
| MC6 | View menu: zoom reset/in/out, full screen (dev: reload, tools) | `applications/desktop/src/app-menu.ts:36` | test `menus_tests::view_and_help_hold_the_old_items_in_the_old_order_with_their_shortcuts` | differs | Finding 16. Test covers the packaged View items. Development commands and zoom storage differ. | J12 |
| MC7 | Window menu: Minimize, Zoom, Close | `applications/desktop/src/app-menu.ts:80` | real menu of a running debug app, read 2026-12-28; `app-menu.ts` with Electron 43.8.7 role labels | same | Minimize, Zoom, Close Window, and the Close All that AppKit adds. | J11 |
| MC8 | Help: Open Logs Folder, Open Data Folder, Report a problem | `applications/desktop/src/app-menu.ts:86` | test `menus_tests::help_opens_the_open_workspaces_folders_with_spaces_and_a_filled_in_issue` | same |  | J13 |
| MC9 | Menu bar icon: "HyperIdle is running", Open, Stop; double click opens | `applications/desktop/src/main.ts:731` | try it in both apps | not tried | Words, order, disabled heading and tooltip are the same (`crates/menu/src/mac.rs`; `tools/app-mac/test.sh` expects them). Double click: Electron 43.8.7 gives the icon its menu the same way, so the first click opens it in both (read in source). Not clicked. | J18 |
| MC10 | Closing or ⌘Q hides; server and agents keep running | `applications/desktop/src/main.ts:764` | `main.ts:738–767`, `main.rs` on_close, `crates/host` and `crates/menu` | same | Old closes windows and hides the Dock icon. Native ends the window process. Neither stops the separate work handled by the server and agents. Open remains on the menu bar. | J18 |
| MC11 | Mac logout/shutdown goes through | `applications/desktop/src/main.ts:764` | `main.ts:192–201,775`, `main.rs` on_close, `crates/menu/src/lib.rs` prepare_dialog | same | Old allows quit on system shutdown. Native has no quit veto and aborts a modal dialog on a quit event. No logout attempted. | J18 |
| MC12 | Second start reopens the running app | `applications/desktop/src/main.ts:249` | test `local::a_second_opening_tells_the_window_that_has_the_workspace` | same |  | J31 |
| MC13 | Start at login set once; then starts without window and dock icon | `applications/desktop/src/main.ts:779` | `main.ts:779`, `crates/login`, `tools/app-mac/login.plist`, `onboarding::start_all` | differs | Owner choice (J20). Old registers once on first packaged launch. Native starts off and registers only when asked. Both login paths start without opening a workspace window. Actual login needs a packaged install. | J20 |
| MC14 | “Server failed to start.” Open Logs / Quit, Return quits | `applications/desktop/src/main.ts:138` | test `failure_tests::each_failure_says_the_old_words_with_the_old_buttons`; test `failure_tests::the_first_button_does_what_it_says_and_quit_does_nothing` | differs | Finding 19. Buttons match, native shows the short host reason. See J38. | J38 |
| MC15 | Database locked dialog: Return retries, Esc quits | `applications/desktop/src/main.ts:473` | test `failure_tests::each_failure_says_the_old_words_with_the_old_buttons`; test `failure_tests::the_first_button_does_what_it_says_and_quit_does_nothing` | same | The lock is now on the workspace host or database (J38). | J38 |
| MC16 | Newer database: Return quits, Esc opens backups folder | `applications/desktop/src/main.ts:491` | test `failure_tests::each_failure_says_the_old_words_with_the_old_buttons`; test `failure_tests::the_first_button_does_what_it_says_and_quit_does_nothing` | same | Both show the database parent, now the workspace folder (J38). | J38 |
| MC17 | Crash dialog "unexpected error" | `applications/desktop/src/main.ts:181` | test `failure_tests::the_crash_box_says_every_line_and_quote_of_the_error`; test `failure_tests::a_crash_logs_nothing_quoted_or_past_the_first_line` | same | The old box shows the complete message, not the stack. Native sends the words through a pipe, including quotes and line breaks. NUL is removed and invalid UTF-8 becomes �. The native log still omits quoted detail. | J38 |
| MC18 | Repeated runner failures trigger the Agent runner stopped notice | `applications/desktop/src/main.ts:645` | test `host::gives_up_on_a_runner_that_keeps_ending` | same | Host test checks one notice. Compare title and log path at crates/host/src/lib.rs:1229. Unsupported notifications covered in MC26. | J14 |
| MC19 | "Please update" notice and dialog | `applications/desktop/src/main.ts:636` | test `runner server::only_another_major_version_is_outdated` (same words; `notices::must_update` shows banner and warning) | same |  | J14 |
| MC20 | Manual start: Version mismatch / remote not responding dialogs | `applications/desktop/src/main.ts:920` | test `host::a_server_of_another_version_is_told_at_once_and_a_silent_one_after_waiting`; test `failure_tests::each_failure_says_the_old_words_with_the_old_buttons` | same |  | J38 |
| MC21 | Folder question of the Mac: title and "Add Folder" | `applications/desktop/src/main.ts:314` | test `people/page_tests::a_folder_is_linked_from_the_macs_question_and_unlinked` | same |  | J31 |
| MC22 | Web links open in the browser; app never navigates away | `applications/desktop/src/window-guard.ts:25` | test `knowledge_tests::only_web_addresses_outside_the_workspace_leave_for_the_browser` | same |  | J5 |
| MC23 | Updates checked every 4 h, installed on quit | `applications/desktop/src/auto-update.ts` | test `crates/menu/tests/update::checks_at_once_and_again_after_each_round` | same |  | none |
| MC24 | Logs rotate in the logs folder | `applications/desktop/src/log-rotation.ts` | tests in `crates/host/src/log_file.rs` (10 MB, 3 files, as old) | same |  | none |
| MC25 | Right-click / text selection behaviour | `applications/desktop/src/window-guard.ts` | test `writing_tests::a_right_click_calls_up_no_menu` | same | Electron 43.8.7 emits context-menu without a default menu and the app has no listener. Rune selects words without opening a menu in fields and written text. Preview pages clear the WebKit menu. Provider sign-in opens in the system browser. | none |
| MC26 | Without notification support a stopped runner opens an error box | `applications/desktop/src/main.ts:652` | crates/host/src/lib.rs:1195 | differs | Finding 21 (accepted): the box is for a system without a notification service, which no Mac is. | J38 |
| MC27 | Folder chooser Cancel leaves the agent unchanged | `applications/desktop/src/main.ts:319` | test `people/page_tests::a_folder_is_linked_from_the_macs_question_and_unlinked` | same |  | none |
| MC28 | “Database migration failed.” Your data is safe. Open Logs also reveals the database | `applications/desktop/src/main.ts:505` | test `failure_tests::the_first_button_does_what_it_says_and_quit_does_nothing`; test `failure_tests::each_failure_says_the_old_words_with_the_old_buttons` | same |  | J38 |
| MC29 | “Server not responding.” The server did not start within 30 seconds. | `applications/desktop/src/main.ts:873` | test `failure_tests::each_failure_says_the_old_words_with_the_old_buttons` | same |  | J38 |
| MC30 | “No local backups were found.” Open Backups Folder remains available | `applications/desktop/src/main.ts:496` | test `failure_tests::each_failure_says_the_old_words_with_the_old_buttons` | same |  | J38 |
| MC31 | “Shared mode requires a server URL.” | `applications/desktop/src/main.ts:991` | J38, joined profile validation | differs | Finding 19. Native cannot open a joined profile without an address. | J38 |
| MC32 | Silent remote at login | `applications/desktop/src/main.ts:919` | test `onboarding::login_keeps_trying_only_the_workspaces_that_did_not_start` | differs | Finding 22 (kept). Old at login: no window, 30 s, box, quit. New: tries a silent shared server every 10 s for 10 minutes, then the same box. Kept for the owner’s own “Start at login” (J20): the network is often not up when a Mac logs in. | J38 |
| MC33 | Menu bar icon tooltip “HyperIdle” | `applications/desktop/src/main.ts:733` | `crates/menu/src/mac.rs` setToolTip; `tools/app-mac/test.sh` expects `tooltip: HyperIdle` | same |  | none |
