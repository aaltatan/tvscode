//! Every command the app implements, by VS Code command ID.

use editor_core::Registry;
use editor_core::command::register_editor_commands;

use crate::app::{App, Effect, Focus, SideView};
use crate::find::Field;
use crate::layout::Direction;
use crate::search_view::{self, Row};
use crate::tabs::Group;

type Handler = fn(&mut App);

/// Share of a split that `increaseViewSize` and `decreaseViewSize` move.
const RESIZE_STEP: f32 = 0.05;

/// Workbench commands that take no arguments and cannot fail.
const WORKBENCH: &[(&str, Handler)] = &[
    ("workbench.action.files.save", App::save_active),
    ("workbench.action.files.saveAs", App::save_as_active),
    ("workbench.action.files.saveAll", App::save_all),
    ("saveAll", App::save_all),
    ("workbench.action.files.newUntitledFile", App::new_untitled),
    ("workbench.action.files.openFile", |app| {
        app.prompt_open(false)
    }),
    ("workbench.action.files.openFolder", |app| {
        app.prompt_open(true)
    }),
    ("workbench.action.quit", App::request_quit),
    // In a terminal there is one window, so closing it quits.
    ("workbench.action.closeWindow", App::request_quit),
    // Tabs.
    ("workbench.action.closeActiveEditor", App::close_active),
    ("workbench.action.closeEditorsInGroup", |app| {
        let tabs = app.group_tabs();

        app.close_tabs(tabs);
    }),
    ("workbench.action.closeAllEditors", |app| {
        let tabs = app.all_tabs();

        app.close_tabs(tabs);
    }),
    ("workbench.action.closeAllGroups", |app| {
        let tabs = app.all_tabs();

        app.close_tabs(tabs);
    }),
    ("workbench.action.closeOtherEditors", |app| {
        let active = app
            .active_group()
            .and_then(Group::active_tab)
            .map(|t| (t.doc, t.view));

        let others = app
            .group_tabs()
            .into_iter()
            .filter(|t| Some(*t) != active)
            .collect();

        app.close_tabs(others);
    }),
    ("workbench.action.closeUnmodifiedEditors", |app| {
        let clean = app
            .group_tabs()
            .into_iter()
            .filter(|(doc, _)| app.docs.get(doc).is_some_and(|d| !d.editor.is_dirty()))
            .collect();

        app.close_tabs(clean);
    }),
    ("workbench.action.closeGroup", App::close_group),
    ("workbench.action.reopenClosedEditor", App::reopen_closed),
    ("workbench.action.nextEditor", |app| app.next_editor(1)),
    ("workbench.action.previousEditor", |app| app.next_editor(-1)),
    ("workbench.action.nextEditorInGroup", |app| {
        step_in_group(app, 1)
    }),
    ("workbench.action.previousEditorInGroup", |app| {
        step_in_group(app, -1)
    }),
    ("workbench.action.lastEditorInGroup", |app| {
        let n = app.active_group().map_or(0, |g| g.tabs.len());

        if n > 0 {
            app.activate_tab(n - 1);
        }
    }),
    // shortcut: no picker yet (Phase 5); Ctrl+Tab switches straight to the previous editor.
    (
        "workbench.action.quickOpenPreviousRecentlyUsedEditorInGroup",
        |app| mru(app, false),
    ),
    (
        "workbench.action.quickOpenLeastRecentlyUsedEditorInGroup",
        |app| mru(app, true),
    ),
    ("workbench.action.keepEditor", |app| {
        if let Some(tab) = app.active_group_mut().and_then(Group::active_tab_mut) {
            tab.preview = false;
        }
    }),
    ("workbench.action.pinEditor", |app| set_pinned(app, true)),
    ("workbench.action.unpinEditor", |app| set_pinned(app, false)),
    ("workbench.action.moveEditorLeftInGroup", |app| {
        move_in_group(app, -1)
    }),
    ("workbench.action.moveEditorRightInGroup", |app| {
        move_in_group(app, 1)
    }),
    // Groups.
    ("workbench.action.splitEditor", |app| {
        app.split(Direction::Right)
    }),
    ("workbench.action.splitEditorRight", |app| {
        app.split(Direction::Right)
    }),
    ("workbench.action.splitEditorLeft", |app| {
        app.split(Direction::Left)
    }),
    ("workbench.action.splitEditorUp", |app| {
        app.split(Direction::Up)
    }),
    ("workbench.action.splitEditorDown", |app| {
        app.split(Direction::Down)
    }),
    // Orthogonal to `workbench.editor.openSideBySideDirection`, which defaults to right.
    ("workbench.action.splitEditorOrthogonal", |app| {
        app.split(Direction::Down)
    }),
    ("workbench.action.focusLeftGroup", |app| {
        app.focus_direction(Direction::Left)
    }),
    ("workbench.action.focusRightGroup", |app| {
        app.focus_direction(Direction::Right)
    }),
    ("workbench.action.focusAboveGroup", |app| {
        app.focus_direction(Direction::Up)
    }),
    ("workbench.action.focusBelowGroup", |app| {
        app.focus_direction(Direction::Down)
    }),
    ("workbench.action.focusNextGroup", |app| {
        app.focus_group_by(1)
    }),
    ("workbench.action.focusPreviousGroup", |app| {
        app.focus_group_by(-1)
    }),
    ("workbench.action.focusActiveEditorGroup", |app| {
        app.focus = Focus::Editor
    }),
    ("workbench.action.focusFirstEditorGroup", |app| {
        app.focus_nth_group(0)
    }),
    ("workbench.action.focusSecondEditorGroup", |app| {
        app.focus_nth_group(1)
    }),
    ("workbench.action.focusThirdEditorGroup", |app| {
        app.focus_nth_group(2)
    }),
    ("workbench.action.focusFourthEditorGroup", |app| {
        app.focus_nth_group(3)
    }),
    ("workbench.action.focusFifthEditorGroup", |app| {
        app.focus_nth_group(4)
    }),
    ("workbench.action.focusSixthEditorGroup", |app| {
        app.focus_nth_group(5)
    }),
    ("workbench.action.focusSeventhEditorGroup", |app| {
        app.focus_nth_group(6)
    }),
    ("workbench.action.focusEighthEditorGroup", |app| {
        app.focus_nth_group(7)
    }),
    ("workbench.action.moveEditorToNextGroup", |app| {
        let next = app
            .layout
            .neighbor(app.active_group, Direction::Right)
            .or_else(|| {
                let order = app.layout.groups();

                let i = order.iter().position(|&g| g == app.active_group)?;

                order.get(i + 1).copied()
            });

        app.move_tab_to_group(next);
    }),
    ("workbench.action.moveEditorToPreviousGroup", |app| {
        let order = app.layout.groups();

        let previous = order
            .iter()
            .position(|&g| g == app.active_group)
            .and_then(|i| i.checked_sub(1))
            .map(|i| order[i]);

        if previous.is_some() {
            app.move_tab_to_group(previous);
        }
    }),
    ("workbench.action.moveEditorToFirstGroup", |app| {
        let first = app.layout.groups().first().copied();

        if first.is_some() {
            app.move_tab_to_group(first);
        }
    }),
    ("workbench.action.moveEditorToLastGroup", |app| {
        let last = app.layout.groups().last().copied();

        if last.is_some() {
            app.move_tab_to_group(last);
        }
    }),
    ("workbench.action.moveActiveEditorGroupLeft", |app| {
        move_group(app, Direction::Left)
    }),
    ("workbench.action.moveActiveEditorGroupRight", |app| {
        move_group(app, Direction::Right)
    }),
    ("workbench.action.moveActiveEditorGroupUp", |app| {
        move_group(app, Direction::Up)
    }),
    ("workbench.action.moveActiveEditorGroupDown", |app| {
        move_group(app, Direction::Down)
    }),
    ("workbench.action.toggleEditorGroupLayout", |app| {
        app.layout.toggle_axis()
    }),
    ("workbench.action.toggleMaximizeEditorGroup", |app| {
        app.maximized = !app.maximized && app.groups.len() > 1;
    }),
    ("workbench.action.increaseViewSize", |app| {
        app.layout.resize(app.active_group, RESIZE_STEP);
    }),
    ("workbench.action.decreaseViewSize", |app| {
        app.layout.resize(app.active_group, -RESIZE_STEP);
    }),
    // Side bar and explorer.
    (
        "workbench.action.toggleSidebarVisibility",
        App::toggle_sidebar,
    ),
    ("workbench.view.explorer", |app| {
        if app.explorer_focused() {
            app.focus = Focus::Editor;
        } else {
            app.show_explorer(true);
        }
    }),
    ("workbench.action.focusSideBar", |app| {
        app.show_explorer(true)
    }),
    ("workbench.action.focusNextPart", toggle_part),
    ("workbench.action.focusPreviousPart", toggle_part),
    ("explorer.newFile", |app| app.prompt_new(false)),
    ("explorer.newFolder", |app| app.prompt_new(true)),
    ("renameFile", |app| explorer(app, App::prompt_rename)),
    ("moveFileToTrash", |app| {
        explorer(app, |a| a.prompt_delete(true))
    }),
    ("deleteFile", |app| {
        explorer(app, |a| a.prompt_delete(false))
    }),
    ("explorer.openToSide", |app| {
        explorer(app, App::explorer_open_to_side)
    }),
    ("list.select", |app| {
        explorer(app, |a| a.explorer_open(true, true));

        if app.list_focused() {
            app.open_list_row(true);
        }

        results(app, |a| {
            if let Some(row @ Row::Match(..)) = a.search.selected() {
                a.open_search_result(row, true);
            }
        });
    }),
    ("explorer.openAndPassFocus", |app| {
        explorer(app, |a| a.explorer_open(false, true))
    }),
    ("filesExplorer.openFilePreserveFocus", |app| {
        explorer(app, |a| a.explorer_open(true, false))
    }),
    ("list.toggleExpand", |app| {
        explorer(app, |a| a.explorer_open(true, false))
    }),
    ("list.expand", |app| {
        explorer(app, |a| match a.explorer.selected() {
            Some(row) if row.is_dir && row.expanded => a.explorer.move_by(1),
            _ => a.explorer_expand(),
        })
    }),
    ("list.collapse", |app| {
        explorer(app, |a| a.explorer.collapse())
    }),
    ("list.collapseAll", |app| {
        explorer(app, |a| a.explorer.collapse_all())
    }),
    ("list.focusDown", |app| list_move(app, 1)),
    ("list.focusUp", |app| list_move(app, -1)),
    ("list.focusFirst", |app| list_move(app, isize::MIN / 2)),
    ("list.focusLast", |app| list_move(app, isize::MAX / 2)),
    ("list.focusPageDown", |app| {
        let page = app
            .explorer
            .height
            .max(app.search.height)
            .max(app.problems.height)
            .max(app.references.view.height)
            .max(1) as isize;

        list_move(app, page)
    }),
    ("list.focusPageUp", |app| {
        let page = app
            .explorer
            .height
            .max(app.search.height)
            .max(app.problems.height)
            .max(app.references.view.height)
            .max(1) as isize;

        list_move(app, -page)
    }),
    // Nothing is multi-selected, so clearing the selection does nothing.
    ("list.clear", |_| {}),
    // The quick-input box and the picker.
    ("quickInput.accept", accept),
    ("workbench.action.acceptSelectedQuickOpenItem", accept),
    ("quickInput.hide", hide),
    ("workbench.action.closeQuickOpen", hide),
    ("quickInput.next", |app| quick_move(app, 1)),
    ("quickInput.previous", |app| quick_move(app, -1)),
    ("quickInput.first", |app| quick_move(app, isize::MIN / 2)),
    ("quickInput.last", |app| quick_move(app, isize::MAX / 2)),
    ("quickInput.pageNext", |app| quick_move(app, PICKER_PAGE)),
    ("quickInput.pagePrevious", |app| {
        quick_move(app, -PICKER_PAGE)
    }),
    (
        "workbench.action.quickOpenNavigateNextInFilePicker",
        |app| quick_move(app, 1),
    ),
    (
        "workbench.action.quickOpenNavigatePreviousInFilePicker",
        |app| quick_move(app, -1),
    ),
    // Quick open.
    ("workbench.action.quickOpen", |app| app.open_picker("")),
    ("workbench.action.showCommands", |app| app.open_picker(">")),
    ("workbench.action.gotoLine", |app| app.open_picker(":")),
    ("workbench.action.gotoSymbol", |app| app.open_picker("@")),
    // Find in the editor.
    ("actions.find", |app| app.find_start(false)),
    ("actions.findWithSelection", |app| app.find_start(false)),
    ("editor.action.startFindReplaceAction", |app| {
        app.find_start(true)
    }),
    ("closeFindWidget", App::find_close),
    ("editor.action.nextMatchFindAction", |app| {
        app.find_step(true)
    }),
    ("editor.action.previousMatchFindAction", |app| {
        app.find_step(false)
    }),
    ("editor.action.nextSelectionMatchFindAction", |app| {
        app.find_selection_step(true)
    }),
    ("editor.action.previousSelectionMatchFindAction", |app| {
        app.find_selection_step(false)
    }),
    (
        "editor.action.selectAllMatches",
        App::select_all_find_matches,
    ),
    ("editor.action.replaceOne", App::replace_one),
    ("editor.action.replaceAll", App::replace_all_in_editor),
    ("toggleFindCaseSensitive", |app| app.find.match_case ^= true),
    ("toggleFindWholeWord", |app| app.find.whole_word ^= true),
    ("toggleFindRegex", |app| app.find.regex ^= true),
    ("togglePreserveCase", |app| app.find.preserve_case ^= true),
    // Search across files.
    ("workbench.action.findInFiles", |app| app.show_search(false)),
    ("workbench.action.replaceInFiles", |app| {
        app.show_search(true)
    }),
    ("workbench.view.search", |app| {
        if app.search_focused() {
            app.focus = Focus::Editor;
        } else {
            app.show_search(false);
        }
    }),
    ("toggleSearchCaseSensitive", |app| {
        app.search.match_case ^= true
    }),
    ("toggleSearchWholeWord", |app| app.search.whole_word ^= true),
    ("toggleSearchRegex", |app| app.search.regex ^= true),
    ("toggleSearchPreserveCase", |app| {
        app.search.preserve_case ^= true
    }),
    ("search.action.focusNextSearchResult", |app| {
        app.search_step(true)
    }),
    ("search.action.focusPreviousSearchResult", |app| {
        app.search_step(false)
    }),
    ("search.action.openResult", |app| {
        results(app, |a| {
            if let Some(row @ Row::Match(..)) = a.search.selected() {
                a.open_search_result(row, true);
            }
        })
    }),
    ("search.action.openResultToSide", |app| {
        results(app, |a| {
            if let Some(row @ Row::Match(..)) = a.search.selected() {
                a.split(Direction::Right);

                a.open_search_result(row, true);
            }
        })
    }),
    ("search.action.replaceAll", App::prompt_replace_in_files),
    // Tab and Shift+Tab between the inputs of the find widget and the Search view.
    ("tvscode.focusNextInput", |app| next_input(app, true)),
    ("tvscode.focusPreviousInput", |app| next_input(app, false)),
    // Navigation history.
    ("workbench.action.selectTheme", App::select_theme),
    ("editor.action.toggleWordWrap", App::toggle_word_wrap),
    ("workbench.action.navigateBack", |app| app.navigate(true)),
    ("workbench.action.navigateForward", |app| {
        app.navigate(false)
    }),
];

/// Rows `quickInput.pageNext` moves; the picker shows this many.
pub const PICKER_PAGE: isize = 15;

const OPEN_EDITOR_AT: [&str; 9] = [
    "workbench.action.openEditorAtIndex1",
    "workbench.action.openEditorAtIndex2",
    "workbench.action.openEditorAtIndex3",
    "workbench.action.openEditorAtIndex4",
    "workbench.action.openEditorAtIndex5",
    "workbench.action.openEditorAtIndex6",
    "workbench.action.openEditorAtIndex7",
    "workbench.action.openEditorAtIndex8",
    "workbench.action.openEditorAtIndex9",
];

pub fn registry() -> Registry<App> {
    let mut registry = Registry::default();

    register_editor_commands(&mut registry, App::focused_editor);

    for &(id, run) in WORKBENCH.iter().chain(LANGUAGE) {
        registry.register(id, move |app, _| {
            run(app);

            Ok(())
        });
    }

    for (i, &id) in OPEN_EDITOR_AT.iter().enumerate() {
        let n = i + 1;

        registry.register(id, move |app, _| {
            if app.active_group().is_some_and(|g| n <= g.tabs.len()) {
                app.activate_tab(n - 1);
            }

            Ok(())
        });
    }

    registry.register("editor.action.clipboardCopyAction", |app, _| {
        if let Some(data) = app.focused_editor().map(|e| e.copy()) {
            app.copy(data);
        }

        Ok(())
    });

    registry.register("editor.action.clipboardCutAction", |app, _| {
        let Some(editor) = app.focused_editor() else {
            return Ok(());
        };

        let data = editor.cut()?;

        app.copy(data);

        Ok(())
    });

    // With the file's variables, which the editor alone does not know.
    registry.register("editor.action.insertSnippet", |app, args| {
        let source = args.and_then(|a| a["snippet"].as_str()).unwrap_or_default();

        let snippet = editor_core::snippet::Snippet::parse(source);

        let Some(doc) = app.active_doc() else {
            return Ok(());
        };

        let variables = app.snippet_variables(doc);

        match app.focused_editor() {
            Some(editor) => editor.insert_snippet(&snippet, (0, 0), &variables, Vec::new()),
            None => Ok(()),
        }
    });

    registry.register("editor.action.clipboardPasteAction", |app, _| {
        app.waiting += 1;

        app.effects.push(Effect::ReadClipboard);

        Ok(())
    });

    registry
}

/// Language server features, the suggest widget, snippets and the Problems and References views.
const LANGUAGE: &[(&str, Handler)] = &[
    ("editor.action.triggerSuggest", |app| {
        app.request_completion(1, None)
    }),
    ("acceptSelectedSuggestion", App::accept_suggestion),
    (
        "acceptAlternativeSelectedSuggestion",
        App::accept_suggestion,
    ),
    ("hideSuggestWidget", App::hide_suggest),
    // The first suggestion is always focused.
    ("focusSuggestion", |_| {}),
    ("selectNextSuggestion", |app| app.suggest_move(1)),
    ("selectPrevSuggestion", |app| app.suggest_move(-1)),
    ("selectNextPageSuggestion", |app| {
        app.suggest_move(crate::assist::SUGGEST_ROWS as isize)
    }),
    ("selectPrevPageSuggestion", |app| {
        app.suggest_move(-(crate::assist::SUGGEST_ROWS as isize))
    }),
    ("editor.action.triggerParameterHints", |app| {
        app.request_signature(1, None)
    }),
    ("closeParameterHints", |app| app.assist.signature = None),
    ("showNextParameterHint", |app| app.signature_step(1)),
    ("showPrevParameterHint", |app| app.signature_step(-1)),
    ("editor.action.showHover", App::show_hover),
    // VS Code closes its hover with Escape inside the widget; here that is a command.
    ("tvscode.hideHover", App::hide_popup),
    ("closeMarkersNavigation", App::hide_popup),
    ("editor.action.marker.next", |app| {
        app.goto_marker(true, false)
    }),
    ("editor.action.marker.prev", |app| {
        app.goto_marker(false, false)
    }),
    ("editor.action.marker.nextInFiles", |app| {
        app.goto_marker(true, true)
    }),
    ("editor.action.marker.prevInFiles", |app| {
        app.goto_marker(false, true)
    }),
    ("editor.action.revealDefinition", |app| {
        app.request_locations(
            "textDocument/definition",
            "definitionProvider",
            "Definition",
        )
    }),
    // There is no peek view: peeking goes there.
    ("editor.action.peekDefinition", |app| {
        app.request_locations(
            "textDocument/definition",
            "definitionProvider",
            "Definition",
        )
    }),
    ("editor.action.revealDeclaration", |app| {
        app.request_locations(
            "textDocument/declaration",
            "declarationProvider",
            "Declaration",
        )
    }),
    ("editor.action.goToTypeDefinition", |app| {
        app.request_locations(
            "textDocument/typeDefinition",
            "typeDefinitionProvider",
            "Type Definition",
        )
    }),
    ("editor.action.goToImplementation", |app| {
        app.request_locations(
            "textDocument/implementation",
            "implementationProvider",
            "Implementation",
        )
    }),
    ("editor.action.peekImplementation", |app| {
        app.request_locations(
            "textDocument/implementation",
            "implementationProvider",
            "Implementation",
        )
    }),
    ("editor.action.goToReferences", App::request_references),
    ("references-view.findReferences", App::request_references),
    ("references-view.next", |app| app.reference_step(true)),
    ("references-view.prev", |app| app.reference_step(false)),
    ("editor.action.rename", App::start_rename),
    ("editor.action.quickFix", |app| {
        app.request_code_actions(false)
    }),
    ("editor.action.autoFix", |app| {
        app.request_code_actions(true)
    }),
    ("editor.action.formatDocument", |app| {
        app.request_format(false)
    }),
    ("editor.action.formatDocument.none", |app| {
        app.request_format(false)
    }),
    ("editor.action.formatSelection", |app| {
        app.request_format(true)
    }),
    ("workbench.action.showAllSymbols", |app| {
        app.open_picker("#")
    }),
    ("workbench.actions.view.problems", |app| {
        app.toggle_problems()
    }),
    ("workbench.panel.markers.view.focus", |app| {
        app.show_list(SideView::Problems)
    }),
    ("workbench.action.problems.focus", |app| {
        app.show_list(SideView::Problems)
    }),
    ("problems.action.open", |app| app.open_list_row(true)),
    ("problems.action.openToSide", |app| app.open_list_row(true)),
];

/// Runs an explorer command only while the explorer has focus.
fn explorer(app: &mut App, f: impl FnOnce(&mut App)) {
    if app.explorer_focused() {
        f(app);
    }
}

fn toggle_part(app: &mut App) {
    if app.explorer_focused() {
        app.focus = Focus::Editor;
    } else if app.sidebar_visible {
        app.focus = Focus::Explorer;
    }
}

fn step_in_group(app: &mut App, by: isize) {
    let Some(group) = app.active_group() else {
        return;
    };

    let n = group.tabs.len() as isize;

    if n > 0 {
        let next = (group.active as isize + by).rem_euclid(n) as usize;

        app.activate_tab(next);
    }
}

/// Switches to the most recently used other tab, or the least recently used one.
fn mru(app: &mut App, least: bool) {
    let Some(order) = app.active_group().map(Group::mru) else {
        return;
    };

    let next = if least { order.last() } else { order.get(1) };

    if let Some(&i) = next {
        app.activate_tab(i);
    }
}

fn set_pinned(app: &mut App, pinned: bool) {
    if let Some(group) = app.active_group_mut() {
        group.set_pinned(pinned);
    }
}

fn move_in_group(app: &mut App, by: isize) {
    if let Some(group) = app.active_group_mut() {
        group.move_active(by);
    }
}

fn move_group(app: &mut App, dir: Direction) {
    if let Some(other) = app.layout.neighbor(app.active_group, dir) {
        app.layout.swap(app.active_group, other);
    }
}

fn quick_move(app: &mut App, by: isize) {
    if let Some(q) = &mut app.quick_input {
        if by.abs() > 1 {
            q.selected = if by < 0 {
                0
            } else {
                q.items.len().saturating_sub(1)
            };
        } else {
            q.move_by(by);
        }
    } else {
        app.picker_move(by);
    }
}

/// Runs a command on the Search view's results only while they have focus.
fn results(app: &mut App, f: impl FnOnce(&mut App)) {
    if app.search_focused() && app.search.field == search_view::Field::Results {
        f(app);
    }
}

/// `list.focus*` in whichever list has focus.
fn list_move(app: &mut App, by: isize) {
    if app.list_focused() {
        app.list_move(by);
    }

    explorer(app, |a| match by {
        isize::MIN..-1000 => a.explorer.cursor = 0,
        _ => a.explorer.move_by(by),
    });

    results(app, |a| match by {
        isize::MIN..-1000 => a.search.cursor = 0,
        _ => a.search.move_by(by),
    });
}

fn accept(app: &mut App) {
    if app.quick_input.is_some() {
        app.accept_quick_input();
    } else {
        app.accept_picker();
    }
}

fn hide(app: &mut App) {
    if app.quick_input.is_some() {
        app.hide_quick_input();
    } else {
        app.hide_picker();
    }
}

/// Moves focus between the inputs of the focused widget.
fn next_input(app: &mut App, forward: bool) {
    if app.search_focused() {
        app.search.field = app.search.field.next(app.search.replace_visible, forward);
    } else if app.find.visible
        && let Some(field) = app.find.field
    {
        app.find.field = Some(match field {
            Field::Find if app.find.replace_visible => Field::Replace,
            _ => Field::Find,
        });
    }
}
