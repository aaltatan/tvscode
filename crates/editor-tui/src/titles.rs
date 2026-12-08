//! Command palette titles, as VS Code (Code-OSS, MIT) shows them. Commands without a title here
//! are not in the palette, like VS Code's cursor and list commands.

pub const TITLES: &[(&str, &str)] = &[
    // File.
    ("workbench.action.files.save", "File: Save"),
    ("workbench.action.files.saveAs", "File: Save As..."),
    ("workbench.action.files.saveAll", "File: Save All"),
    (
        "workbench.action.files.newUntitledFile",
        "File: New Untitled Text File",
    ),
    ("workbench.action.files.openFile", "File: Open File..."),
    ("workbench.action.files.openFolder", "File: Open Folder..."),
    ("workbench.action.quit", "Quit"),
    ("workbench.action.closeWindow", "Close Window"),
    ("explorer.newFile", "File: New File..."),
    ("explorer.newFolder", "File: New Folder..."),
    // Go.
    ("workbench.action.quickOpen", "Go to File..."),
    ("workbench.action.showCommands", "Show All Commands"),
    ("workbench.action.gotoLine", "Go to Line/Column..."),
    ("workbench.action.selectTheme", "Preferences: Color Theme"),
    ("editor.action.toggleWordWrap", "View: Toggle Word Wrap"),
    ("editor.action.jumpToBracket", "Go to Bracket"),
    // Language features.
    ("editor.action.triggerSuggest", "Trigger Suggest"),
    (
        "editor.action.triggerParameterHints",
        "Trigger Parameter Hints",
    ),
    ("editor.action.showHover", "Show or Focus Hover"),
    (
        "editor.action.marker.next",
        "Go to Next Problem (Error, Warning, Info)",
    ),
    (
        "editor.action.marker.prev",
        "Go to Previous Problem (Error, Warning, Info)",
    ),
    (
        "editor.action.marker.nextInFiles",
        "Go to Next Problem in Files (Error, Warning, Info)",
    ),
    (
        "editor.action.marker.prevInFiles",
        "Go to Previous Problem in Files (Error, Warning, Info)",
    ),
    ("editor.action.revealDefinition", "Go to Definition"),
    ("editor.action.revealDeclaration", "Go to Declaration"),
    ("editor.action.goToTypeDefinition", "Go to Type Definition"),
    ("editor.action.goToImplementation", "Go to Implementations"),
    ("editor.action.goToReferences", "Go to References"),
    (
        "references-view.findReferences",
        "References: Find All References",
    ),
    ("editor.action.rename", "Rename Symbol"),
    ("editor.action.quickFix", "Quick Fix..."),
    ("editor.action.autoFix", "Auto Fix..."),
    ("editor.action.formatDocument", "Format Document"),
    ("editor.action.formatSelection", "Format Selection"),
    (
        "workbench.action.showAllSymbols",
        "Go to Symbol in Workspace...",
    ),
    ("workbench.actions.view.problems", "View: Toggle Problems"),
    ("workbench.action.navigateBack", "Go Back"),
    ("workbench.action.navigateForward", "Go Forward"),
    // Find and search.
    ("actions.find", "Find"),
    ("editor.action.startFindReplaceAction", "Replace"),
    ("editor.action.nextMatchFindAction", "Find Next"),
    ("editor.action.previousMatchFindAction", "Find Previous"),
    (
        "editor.action.nextSelectionMatchFindAction",
        "Find Next Selection",
    ),
    (
        "editor.action.previousSelectionMatchFindAction",
        "Find Previous Selection",
    ),
    ("editor.action.replaceAll", "Replace All"),
    ("workbench.action.findInFiles", "Search: Find in Files"),
    (
        "workbench.action.replaceInFiles",
        "Search: Replace in Files",
    ),
    ("workbench.view.search", "View: Show Search"),
    (
        "search.action.focusNextSearchResult",
        "Search: Focus Next Search Result",
    ),
    (
        "search.action.focusPreviousSearchResult",
        "Search: Focus Previous Search Result",
    ),
    // View.
    (
        "workbench.action.toggleSidebarVisibility",
        "View: Toggle Primary Side Bar Visibility",
    ),
    ("workbench.view.explorer", "View: Show Explorer"),
    (
        "workbench.action.focusSideBar",
        "View: Focus into Primary Side Bar",
    ),
    ("workbench.action.focusNextPart", "View: Focus Next Part"),
    (
        "workbench.action.focusPreviousPart",
        "View: Focus Previous Part",
    ),
    ("workbench.action.closeActiveEditor", "View: Close Editor"),
    (
        "workbench.action.closeEditorsInGroup",
        "View: Close All Editors in Group",
    ),
    (
        "workbench.action.closeAllEditors",
        "View: Close All Editors",
    ),
    (
        "workbench.action.closeAllGroups",
        "View: Close All Editor Groups",
    ),
    (
        "workbench.action.closeOtherEditors",
        "View: Close Other Editors in Group",
    ),
    (
        "workbench.action.closeUnmodifiedEditors",
        "View: Close Saved Editors in Group",
    ),
    ("workbench.action.closeGroup", "View: Close Editor Group"),
    (
        "workbench.action.reopenClosedEditor",
        "View: Reopen Closed Editor",
    ),
    ("workbench.action.nextEditor", "View: Open Next Editor"),
    (
        "workbench.action.previousEditor",
        "View: Open Previous Editor",
    ),
    (
        "workbench.action.nextEditorInGroup",
        "View: Open Next Editor in Group",
    ),
    (
        "workbench.action.previousEditorInGroup",
        "View: Open Previous Editor in Group",
    ),
    (
        "workbench.action.lastEditorInGroup",
        "View: Open Last Editor in Group",
    ),
    (
        "workbench.action.quickOpenPreviousRecentlyUsedEditorInGroup",
        "View: Quick Open Previous Recently Used Editor in Group",
    ),
    (
        "workbench.action.quickOpenLeastRecentlyUsedEditorInGroup",
        "View: Quick Open Least Recently Used Editor in Group",
    ),
    ("workbench.action.keepEditor", "View: Keep Editor"),
    ("workbench.action.pinEditor", "View: Pin Editor"),
    ("workbench.action.unpinEditor", "View: Unpin Editor"),
    (
        "workbench.action.moveEditorLeftInGroup",
        "View: Move Editor Left",
    ),
    (
        "workbench.action.moveEditorRightInGroup",
        "View: Move Editor Right",
    ),
    ("workbench.action.splitEditor", "View: Split Editor"),
    (
        "workbench.action.splitEditorRight",
        "View: Split Editor Right",
    ),
    (
        "workbench.action.splitEditorLeft",
        "View: Split Editor Left",
    ),
    ("workbench.action.splitEditorUp", "View: Split Editor Up"),
    (
        "workbench.action.splitEditorDown",
        "View: Split Editor Down",
    ),
    (
        "workbench.action.splitEditorOrthogonal",
        "View: Split Editor in Orthogonal Direction",
    ),
    (
        "workbench.action.focusLeftGroup",
        "View: Focus Left Editor Group",
    ),
    (
        "workbench.action.focusRightGroup",
        "View: Focus Right Editor Group",
    ),
    (
        "workbench.action.focusAboveGroup",
        "View: Focus Editor Group Above",
    ),
    (
        "workbench.action.focusBelowGroup",
        "View: Focus Editor Group Below",
    ),
    (
        "workbench.action.focusNextGroup",
        "View: Focus Next Editor Group",
    ),
    (
        "workbench.action.focusPreviousGroup",
        "View: Focus Previous Editor Group",
    ),
    (
        "workbench.action.focusActiveEditorGroup",
        "View: Focus Active Editor Group",
    ),
    (
        "workbench.action.focusFirstEditorGroup",
        "View: Focus First Editor Group",
    ),
    (
        "workbench.action.focusSecondEditorGroup",
        "View: Focus Second Editor Group",
    ),
    (
        "workbench.action.focusThirdEditorGroup",
        "View: Focus Third Editor Group",
    ),
    (
        "workbench.action.focusFourthEditorGroup",
        "View: Focus Fourth Editor Group",
    ),
    (
        "workbench.action.focusFifthEditorGroup",
        "View: Focus Fifth Editor Group",
    ),
    (
        "workbench.action.focusSixthEditorGroup",
        "View: Focus Sixth Editor Group",
    ),
    (
        "workbench.action.focusSeventhEditorGroup",
        "View: Focus Seventh Editor Group",
    ),
    (
        "workbench.action.focusEighthEditorGroup",
        "View: Focus Eighth Editor Group",
    ),
    (
        "workbench.action.moveEditorToNextGroup",
        "View: Move Editor into Next Group",
    ),
    (
        "workbench.action.moveEditorToPreviousGroup",
        "View: Move Editor into Previous Group",
    ),
    (
        "workbench.action.moveEditorToFirstGroup",
        "View: Move Editor into First Group",
    ),
    (
        "workbench.action.moveEditorToLastGroup",
        "View: Move Editor into Last Group",
    ),
    (
        "workbench.action.moveActiveEditorGroupLeft",
        "View: Move Editor Group Left",
    ),
    (
        "workbench.action.moveActiveEditorGroupRight",
        "View: Move Editor Group Right",
    ),
    (
        "workbench.action.moveActiveEditorGroupUp",
        "View: Move Editor Group Up",
    ),
    (
        "workbench.action.moveActiveEditorGroupDown",
        "View: Move Editor Group Down",
    ),
    (
        "workbench.action.toggleEditorGroupLayout",
        "View: Toggle Vertical/Horizontal Editor Layout",
    ),
    (
        "workbench.action.toggleMaximizeEditorGroup",
        "View: Toggle Maximize Editor Group",
    ),
    (
        "workbench.action.increaseViewSize",
        "View: Increase Current View Size",
    ),
    (
        "workbench.action.decreaseViewSize",
        "View: Decrease Current View Size",
    ),
    // Edit and selection.
    ("undo", "Undo"),
    ("redo", "Redo"),
    ("cursorUndo", "Cursor Undo"),
    ("cursorRedo", "Cursor Redo"),
    ("editor.action.clipboardCopyAction", "Copy"),
    ("editor.action.clipboardCutAction", "Cut"),
    ("editor.action.clipboardPasteAction", "Paste"),
    ("editor.action.indentLines", "Indent Line"),
    ("editor.action.outdentLines", "Outdent Line"),
    ("editor.action.commentLine", "Toggle Line Comment"),
    ("editor.action.addCommentLine", "Add Line Comment"),
    ("editor.action.removeCommentLine", "Remove Line Comment"),
    ("editor.action.blockComment", "Toggle Block Comment"),
    ("editor.action.moveLinesUpAction", "Move Line Up"),
    ("editor.action.moveLinesDownAction", "Move Line Down"),
    ("editor.action.copyLinesUpAction", "Copy Line Up"),
    ("editor.action.copyLinesDownAction", "Copy Line Down"),
    ("editor.action.deleteLines", "Delete Line"),
    ("editor.action.insertLineBefore", "Insert Line Above"),
    ("editor.action.insertLineAfter", "Insert Line Below"),
    ("editor.action.joinLines", "Join Lines"),
    (
        "editor.action.trimTrailingWhitespace",
        "Trim Trailing Whitespace",
    ),
    ("editor.action.sortLinesAscending", "Sort Lines Ascending"),
    ("editor.action.sortLinesDescending", "Sort Lines Descending"),
    (
        "editor.action.transformToUppercase",
        "Transform to Uppercase",
    ),
    (
        "editor.action.transformToLowercase",
        "Transform to Lowercase",
    ),
    (
        "editor.action.transformToTitlecase",
        "Transform to Title Case",
    ),
    ("editor.action.insertCursorAbove", "Add Cursor Above"),
    ("editor.action.insertCursorBelow", "Add Cursor Below"),
    (
        "editor.action.insertCursorAtEndOfEachLineSelected",
        "Add Cursors to Line Ends",
    ),
    (
        "editor.action.addSelectionToNextFindMatch",
        "Add Selection To Next Find Match",
    ),
    (
        "editor.action.moveSelectionToNextFindMatch",
        "Move Last Selection To Next Find Match",
    ),
    (
        "editor.action.selectHighlights",
        "Select All Occurrences of Find Match",
    ),
    ("expandLineSelection", "Expand Line Selection"),
    ("editor.action.smartSelect.expand", "Expand Selection"),
    ("editor.action.smartSelect.shrink", "Shrink Selection"),
];
