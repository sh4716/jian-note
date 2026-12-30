//! Shared UI state types and application Message definitions.

use crate::core::ipc::IpcCommand;
use crate::platform::PlatformEvent;
use iced::widget::text_editor;
use iced::{Point, Size, window};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTab {
    Clipboard,
    Notes,
    Snippets,
    Toolbox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardFilter {
    All,
    Text,
    Image,
    File,
    Pinned,
}

impl ClipboardFilter {
    pub fn as_db_filter(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Text => "text",
            Self::Image => "image",
            Self::File => "file",
            Self::Pinned => "pinned",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolboxSubTab {
    PdfWash,
    RmbUpper,
    Desensitize,
    WordStats,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DockedEdge {
    Left,
    Right,
    Top,
}

#[derive(Debug, Clone, Default)]
pub struct EdgeDockState {
    pub docked_edge: Option<DockedEdge>,
    pub is_hidden: bool,
    pub is_focused: bool,
    pub visible_pos: Option<Point>,
    pub hide_seq: u64,
    pub hide_pending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfirmKind {
    QuitApp,
    ClearUnpinnedClipboard,
    DeleteNote(i64),
    DeleteSnippet(i64, String),
    ImportBackup(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowKind {
    Main,
    FloatingNote {
        note_id: i64,
        todo_item_index: Option<usize>,
    },
    Settings,
    About,
    ReminderPicker {
        note_id: i64,
    },
    ReminderAlert {
        note_id: i64,
    },
    SnippetEditor {
        snippet_id: Option<i64>,
    },
    ImagePreview {
        path: PathBuf,
        title: String,
    },
    TextPreview {
        item_id: i64,
    },
    Confirm(ConfirmKind),
}

pub type FloatingKey = (i64, Option<usize>);

/// Session state JSON schema — 100% compatible with Python's `floating_notes_session`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FloatingSessionState {
    pub note_id: i64,
    pub todo_item_index: Option<usize>,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub always_on_top: bool,
    pub opacity_idx: usize,
    #[serde(default)]
    pub docked_edge: Option<DockedEdge>,
}

pub struct FloatingNoteRuntime {
    pub window_id: window::Id,
    pub note_id: i64,
    pub todo_item_index: Option<usize>,
    pub title: String,
    pub note_type: String,
    pub theme_color: String,
    pub remind_at: Option<i64>,
    pub text_content: text_editor::Content,
    pub todo_rows: Vec<(bool, String)>,
    pub new_todo_input: String,
    pub single_todo_checked: bool,
    pub single_todo_content: text_editor::Content,
    pub always_on_top: bool,
    pub opacity_idx: usize,
    pub pos: Point,
    pub size: Size,
    pub dock: EdgeDockState,
    pub status_text: String,
    pub dirty_seq: u64,
    pub flashing: bool,
    pub flash_phase: bool,
    pub menu_open: bool,
}

pub struct ReminderPickerState {
    pub note_id: i64,
    pub note_title: String,
    pub current_remind_at: Option<i64>,
    pub date_str: String,      // YYYY-MM-DD
    pub time_str: String,      // HH:MM
    pub repeat_rule: String,   // "none" | "daily" | "weekdays" | "weekly" | "monthly"
    pub error_msg: Option<String>,
}

pub struct TextPreviewState {
    pub item_id: i64,
    pub title: String,
    pub content: text_editor::Content,
}

pub struct SnippetEditorState {
    pub snippet_id: Option<i64>,
    pub group_name: String,
    pub title: String,
    pub content: text_editor::Content,
    pub error_msg: Option<String>,
}

#[derive(Debug, Clone)]
pub enum Message {
    // System / lifecycle / IPC / platform events
    PlatformEvent(PlatformEvent),
    IpcCommand(IpcCommand),
    WindowEvent(window::Id, window::Event),
    KeyboardShortcut(window::Id, iced::keyboard::Key, iced::keyboard::Modifiers, bool),
    WindowRawId(window::Id, u64),
    WindowScaleFactor(window::Id, f32),
    FloatingReapplyTaskbarSkip(window::Id),
    MainWindowOpened(window::Id),
    ChildWindowOpened(window::Id, WindowKind),
    CloseWindow(window::Id),

    // Low-frequency timers (no 60fps loop when idle!)
    ReminderPollTick,
    FlashToggleTick,
    EdgePollTick,
    DragTick,
    ToastExpired(u64),
    AboutCopyReset(bool), // true = url, false = env

    // Main window chrome & edge docking
    FocusTextEditor(iced::widget::Id),
    DragWindow(window::Id),
    DragResizeWindow(window::Id, window::Direction),
    SwitchTab(ActiveTab),
    TogglePause,
    ToggleMainPin,
    HideMainToTray,
    OpenSettings,
    OpenAbout,
    RequestQuit,
    MainWindowHoverEnter,
    MainWindowHoverExit,
    EdgeHideTimeout(u64),
    MainPositionFetched(Option<Point>),
    MainSizeFetched(Size),

    // Tab 0: Clipboard
    ClipboardSearchChanged(String),
    ClipboardSearchClear,
    ClipboardFilterChanged(ClipboardFilter),
    ClipboardSyncNow,
    ClipboardCopyItem(i64),
    ClipboardWashItem(i64),
    ClipboardPinItem(i64),
    ClipboardDeleteItem(i64),
    ClipboardPreviewImage(i64),
    ClipboardOpenTextPreview(i64),
    ClipboardLoadMore,
    ClipboardOpenInToolbox(i64),
    ClipboardToNote(i64),
    ClipboardRequestClearUnpinned,
    TextPreviewAction(text_editor::Action),
    TextPreviewCopy(window::Id),
    TextPreviewWashAndCopy(window::Id),
    TextPreviewToNote(window::Id),

    // Tab 1: Notes / Todos
    NoteSearchChanged(String),
    NoteSearchClear,
    NoteCreate(String), // "text" | "todo"
    NoteSelect(i64),
    NoteTitleChanged(String),
    NoteTextAction(text_editor::Action),
    NoteToggleMode,
    NoteSetColor(String),
    NoteTogglePin,
    NoteOpenReminderPicker(i64),
    NoteRequestDelete,
    NoteUndoDelete,
    NoteExportCurrent,
    NoteExportPicked(Option<PathBuf>),
    NotePopoutCurrent,
    NoteSplitCurrentTodos,
    NoteTodoToggle(usize, bool),
    NoteTodoTextChanged(usize, String),
    NoteTodoDelete(usize),
    NoteTodoPopout(usize),
    NoteTodoNewInputChanged(String),
    NoteTodoAddItem,
    NoteAutoSaveTick(u64),

    // Floating sticky notes
    FloatingTitleChanged(FloatingKey, String),
    FloatingTextAction(FloatingKey, text_editor::Action),
    FloatingTodoToggle(FloatingKey, usize, bool),
    FloatingTodoTextChanged(FloatingKey, usize, String),
    FloatingTodoDelete(FloatingKey, usize),
    FloatingTodoPopout(FloatingKey, usize),
    FloatingTodoNewInputChanged(FloatingKey, String),
    FloatingTodoAddItem(FloatingKey),
    FloatingSingleTodoToggle(FloatingKey, bool),
    FloatingSingleTodoAction(FloatingKey, text_editor::Action),
    FloatingSplitAll(i64),
    FloatingTogglePin(FloatingKey),
    FloatingToggleMenu(FloatingKey),
    FloatingCloseMenu(FloatingKey),
    FloatingMenuNoop,
    FloatingOpenReminder(FloatingKey),
    FloatingSetOpacity(FloatingKey, usize),
    FloatingSetColor(FloatingKey, String),
    FloatingStopFlash(FloatingKey),
    FloatingHoverEnter(FloatingKey),
    FloatingHoverExit(FloatingKey),
    FloatingEdgeHideTimeout(FloatingKey, u64),
    FloatingAutoSaveTick(FloatingKey, u64),
    FloatingClose(FloatingKey),

    // Tab 2: Snippets
    SnippetSearchChanged(String),
    SnippetSearchClear,
    SnippetSelectGroup(String),
    SnippetCopy(i64),
    SnippetOpenAdd,
    SnippetOpenEdit(i64),
    SnippetRequestDelete(i64),
    SnippetEditorGroupChanged(String),
    SnippetEditorTitleChanged(String),
    SnippetEditorContentAction(text_editor::Action),
    SnippetEditorSave,

    // Tab 3: Toolbox
    ToolboxSelectSubTab(ToolboxSubTab),
    WashPasteFromClipboard,
    WashRun,
    WashClear,
    WashToggleCjkSpaces(bool),
    WashToggleParaGap(bool),
    WashInputAction(text_editor::Action),
    WashOutputAction(text_editor::Action),
    WashCopyOutput,
    RmbInputChanged(String),
    RmbLoadFromClipboard,
    RmbCopyResult,
    MaskPasteFromClipboard,
    MaskRun,
    MaskInputAction(text_editor::Action),
    MaskOutputAction(text_editor::Action),
    MaskCopyOutput,
    StatsPasteFromClipboard,
    StatsInputAction(text_editor::Action),

    // Settings dialog
    SettingsThemeSelected(String),
    SettingsOpacityChanged(f32),
    SettingsAutostartToggled(bool),
    SettingsReminderSoundToggled(bool),
    SettingsOpenLogDir,
    SettingsHotkeyInputChanged(String),
    SettingsApplyHotkey,
    SettingsCopyToggleCmd,
    SettingsEdgeDockToggled(bool),
    SettingsHideDelayStep(i64),
    SettingsAutoPasteToggled(bool),
    SettingsAutoHideOnPasteToggled(bool),
    SettingsMaxItemsStep(i64),
    SettingsExpireDaysStep(i64),
    SettingsChangeDataDir,
    SettingsDataDirPicked(Option<PathBuf>),
    SettingsExportBackup,
    SettingsExportZipPicked(Option<PathBuf>),
    SettingsImportBackup,
    SettingsImportZipPicked(Option<PathBuf>),

    // About dialog
    AboutCopyUrl,
    AboutCopyEnv,

    // Reminder picker & alert
    ReminderPresetMinutes(i64),
    ReminderPresetToday1730,
    ReminderPresetTomorrow0900,
    ReminderDateChanged(String),
    ReminderTimeChanged(String),
    ReminderRepeatSelected(String),
    ReminderConfirmSet,
    ReminderConfirmClear,
    ReminderAlertAcknowledge(i64, window::Id),
    ReminderAlertStopRepeat(i64, window::Id),
    ReminderAlertSnooze(i64, i64, window::Id),
    ReminderAlertOpenNote(i64, window::Id),

    // Generic confirm dialog
    ConfirmAccepted(ConfirmKind, window::Id),
}
