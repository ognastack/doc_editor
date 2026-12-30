//! The design values, in three tiers: a palette of named colours, what colours mean
//! (surfaces, text, borders, states…), and the parts of the app built from them (rows, cards,
//! dialogs, the status bar…). Each part has its own values even where they match another's,
//! so a theme can change one role without moving the rest.

use crate::Dense;
use crate::scale::{Density, Elevation, IconScale, Motion, RadiusScale, SpaceScale, Typography};
use crate::{group, plain_group};

// ---------------------------------------------------------------------------------------------
// Tier 1: the palette.

group! {
    /// Named colours the rest of a theme is built from.
    pub struct Palette {
        /// The window behind everything.
        color bg,
        /// Cards and raised controls.
        color card,
        /// A card's hairline edge.
        color card_border,
        color text,
        color text_secondary,
        color separator,
        /// Translucent fills: a control's track, an off control, an indicator.
        color control_track,
        color control_off,
        color indicator,
        color knob,
        color hover,
        color press,
        color shadow,
        color shadow_soft,
        color edge,
        color knob_shadow,
        /// The app's accent.
        color accent,
        /// The toolkit's own blue, behind accent-filled controls.
        color blue,
        color purple,
        color white,
        color black,
        /// The accent colours offered in Appearance, by name, with a value for each mode.
        color red,
        color yellow,
        color green,
        color cyan,
        color azure,
        color violet,
        color magenta,
        /// The editor, preview, sidebar, window chrome and status bar.
        color editor,
        color preview,
        color sidebar,
        color chrome,
        color statusbar,
    }
}

// ---------------------------------------------------------------------------------------------
// Tier 2: meaning.

group! {
    /// Surfaces from the deepest to the top-most.
    pub struct Surfaces {
        /// The window behind everything.
        color page,
        /// Below the base: insets, wells, a pane's background.
        color sunken,
        /// Panels and controls.
        color base,
        /// Cards and dialogs over the base.
        color raised,
        /// Popovers and menus.
        color overlay,
        /// An inverted surface (tooltips, contrast buttons).
        color inverse,
        /// The window's top bar and toolbars.
        color chrome,
        color sidebar,
        color statusbar,
        color editor,
        color preview,
    }
}

group! {
    /// Translucent fills over a surface, weakest first.
    pub struct Fills {
        color subtle,
        color muted,
        color strong,
    }
}

group! {
    /// Text colours.
    pub struct TextColors {
        color base,
        color muted,
        color faint,
        color inverse,
        color accent,
    }
}

group! {
    /// Icon colours.
    pub struct IconColors {
        color base,
        color muted,
        color faint,
        color inverse,
        color accent,
    }
}

group! {
    /// Borders and rules.
    pub struct Borders {
        color muted,
        color base,
        color strong,
        /// Keyboard focus rings.
        color focus,
    }
}

group! {
    /// The accent and what sits on it.
    pub struct Accent {
        color base,
        /// Accent-filled controls.
        color solid,
        /// Text and icons on `solid`.
        color on_solid,
        /// A view's main button (New Vault, Allow once): Classic's in the inverse colour,
        /// Modern's in the accent; and its text.
        color primary,
        color on_primary,
    }
}

group! {
    /// Hover, press and the dimming behind modals.
    pub struct Interaction {
        color hover,
        color pressed,
        color scrim,
    }
}

group! {
    /// One status: a tinted background, its text, border and icon.
    pub struct StateColors {
        color bg,
        color fg,
        color border,
        color icon,
    }
}

group! {
    /// The four statuses.
    pub struct States {
        group success: StateColors<C>,
        group warning: StateColors<C>,
        group danger: StateColors<C>,
        group info: StateColors<C>,
    }
}

group! {
    /// Selected text and the caret.
    pub struct Selection {
        /// The editor's selection.
        color bg,
        /// The editor's caret; unset, the toolkit's.
        opt_color caret,
    }
}

group! {
    /// Find matches.
    pub struct Find {
        color match_bg,
        color current_bg,
        color current_ring,
    }
}

group! {
    /// `[[Wikilinks]]` in the preview, to notes that exist and to ones that don't yet.
    pub struct Wikilinks {
        color resolved,
        color resolved_bg,
        color resolved_hover_bg,
        color missing,
        color missing_bg,
        color missing_hover_bg,
        /// Padding around the tinted background.
        value pad: f32,
    }
}

// ---------------------------------------------------------------------------------------------
// Tier 3: parts.

/// A control's box at one size.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ControlBox {
    pub height: f32,
    pub padding_x: f32,
    pub radius: f32,
    pub icon: f32,
}

impl Dense for ControlBox {
    /// Its height and side padding; its corners and icon keep their size.
    fn dense(&self, k: f32) -> Self {
        ControlBox {
            height: self.height.dense(k),
            padding_x: self.padding_x.dense(k),
            ..*self
        }
    }
}

/// The toolkit's control sizes, smallest first: mini, small, regular, large, extra large.
pub type BySize<T> = [T; 5];

/// A switch's track and knob.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SwitchBox {
    pub track_width: f32,
    pub track_height: f32,
    pub knob_width: f32,
    pub knob_height: f32,
    /// Between the track's edge and the knob.
    pub inset: f32,
}

plain_group! {
    /// The toolkit's own controls, as far as a theme sets them: what isn't here keeps the
    /// toolkit's look.
    pub struct ControlTokens {
        /// The focus ring every control draws, as `[width, offset]` (a negative offset draws
        /// it inside the edge); unset, each control keeps its own.
        value focus_ring: Option<[f32; 2]>,
        /// Switches by size.
        value switches: BySize<SwitchBox>,
        /// A checkbox: between box and label, between label and description, and their lines.
        dim checkbox_gap: f32,
        dim checkbox_text_gap: f32,
        value checkbox_label_line: f32,
        value checkbox_description_line: f32,
        /// Segmented controls: height, a segment's side room, corners, the groove around the
        /// chosen segment and between segments.
        dim segmented_height: f32,
        dim segmented_padding_x: f32,
        value segmented_radius: f32,
        value segmented_inset: f32,
        dim segmented_gap: f32,
        /// Menus: room around their rows and either side of a separator (compact, then
        /// standard), and their borders.
        dim menu_padding: f32,
        dim menu_standard_padding: f32,
        dim menu_separator: f32,
        dim menu_standard_separator: f32,
        value menu_border_width: f32,
        value menu_standard_border_width: f32,
        /// A menu's or a picker's row: its height and corners.
        dim popup_row_height: f32,
        value popup_row_radius: f32,
        /// The toolkit's dialogs: corners and room.
        value dialog_radius: f32,
        dim dialog_padding: f32,
        /// Keycaps: height (and least width), side room, corners, rim, and their label's line.
        dim keybind_height: f32,
        dim keybind_padding_x: f32,
        value keybind_radius: f32,
        value keybind_border_width: f32,
        value keybind_line: f32,
        /// Text areas: room, line and least height.
        dim text_area_padding: f32,
        value text_area_line: f32,
        dim text_area_min_height: f32,
        /// Progress bars: height, rim, and the track's and fill's corners.
        value progress_height: f32,
        value progress_border_width: f32,
        value progress_track_radius: f32,
        value progress_fill_radius: f32,
        /// A divider's thickness.
        value divider: f32,
    }
}

plain_group! {
    /// Push buttons and icon buttons.
    pub struct ButtonTokens {
        /// Push buttons by size.
        dim sizes: BySize<ControlBox>,
        /// Square icon buttons by size (`height` is the side; `padding_x` is unused).
        dim icon_sizes: BySize<ControlBox>,
    }
}

plain_group! {
    /// Text fields.
    pub struct FieldTokens {
        dim height: f32,
        dim large_height: f32,
        dim padding_x: f32,
        value radius: f32,
        value focus_width: f32,
        value focus_offset: f32,
    }
}

group! {
    /// A box: its fill, border, corners and the room inside it.
    pub struct BoxStyle {
        color fill,
        color border,
        /// 0 draws no border.
        value border_width: f32,
        value radius: f32,
        dim padding_x: f32,
        dim padding_y: f32,
        /// Between the box's children.
        dim gap: f32,
    }
}

group! {
    /// A row in a list (palette results, switchers, pickers).
    pub struct RowTokens {
        value radius: f32,
        dim padding_x: f32,
        dim padding_y: f32,
        /// Between the row's leading group and its trailing text.
        dim gap: f32,
        /// Between the icon and the label.
        dim inner_gap: f32,
        /// Between rows.
        dim spacing: f32,
        /// Between a title and its second line.
        dim line_gap: f32,
        /// The selected row's fill.
        color selected_fill,
        value icon: f32,
    }
}

group! {
    /// A row in a sidebar tree (tags, outline).
    pub struct TreeRowTokens {
        value radius: f32,
        dim padding_left: f32,
        dim padding_right: f32,
        dim padding_y: f32,
        dim child_padding_y: f32,
        dim gap: f32,
        /// Indent per level.
        dim indent: f32,
        /// Extra indent of a tag's notes under it.
        dim child_indent: f32,
        /// Between rows.
        dim spacing: f32,
        /// An open or current row's fill, and the fill of others.
        color open_fill,
        color current_fill,
        color rest_fill,
        value icon: f32,
    }
}

group! {
    /// Small labelled boxes: command categories, capability tags, status bar chips.
    pub struct ChipTokens {
        value radius: f32,
        dim padding_x: f32,
        dim padding_y: f32,
        dim gap: f32,
        value icon: f32,
        color fill,
        /// A chip that stands out (a plugin's command).
        color accent_fill,
        color border,
        /// A quieter edge (a plugin's capabilities).
        color soft_border,
        value border_width: f32,
        /// Between chips in a row.
        dim spacing: f32,
    }
}

group! {
    /// Round-ended labels (statuses, tags).
    pub struct PillTokens {
        value radius: f32,
        dim padding_x: f32,
        dim padding_y: f32,
        dim gap: f32,
        color fill,
        color accent_fill,
        color accent_border,
        value border_width: f32,
    }
}

/// How panes sit in the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PanelStyle {
    /// Edge to edge, split by rules.
    #[default]
    Flat,
    /// Rounded cards with gutters between them.
    Card,
}

group! {
    /// Side panes (backlinks, tags, agent, graph).
    pub struct PanelTokens {
        /// Flat panes, or rounded cards on the page with gutters between them.
        value style: PanelStyle,
        /// A card pane's corners (a radius step, so the Corners choice applies), its edge, and
        /// the gutter between card panes and around them.
        value card_radius: f32,
        value card_border_width: f32,
        dim gutter: f32,
        /// The page card panes sit on.
        color page,
        /// A pane's header row.
        dim header_height: f32,
        dim header_padding_x: f32,
        dim header_gap: f32,
        /// Inside the pane.
        dim padding: f32,
        dim gap: f32,
        /// Between sections.
        dim section_gap: f32,
        /// An empty pane's message.
        dim empty_padding: f32,
        /// A window's toolbar or header row (review, activity, a file): its ends, its height's
        /// room and between its items.
        dim toolbar_padding_x: f32,
        dim toolbar_padding_y: f32,
        dim toolbar_gap: f32,
        /// A small extra window's body (a plugin's window, quick capture), and between its parts.
        dim window_padding: f32,
        dim window_gap: f32,
        dim capture_gap: f32,
    }
}

group! {
    /// Popovers, the command palette and the slash menu.
    pub struct PopoverTokens {
        /// The toolkit's popover width limits and border.
        dim min_width: f32,
        dim max_width: f32,
        value border_width: f32,
        /// The command palette and switchers.
        group palette: BoxStyle<C>,
        dim palette_width: f32,
        /// Room around the palette's list.
        dim list_padding: f32,
        /// Room between the window's edge and the palette.
        dim margin_x: f32,
        /// The slash menu.
        group menu: BoxStyle<C>,
        value menu_row_radius: f32,
        dim menu_row_padding_x: f32,
        dim menu_row_gap: f32,
        /// A small floating box (hints, an inline toolbar).
        group tip: BoxStyle<C>,
        /// The palette's tallest, and its list's; the room its list leaves below the palette's
        /// top (its input and the margin under it).
        dim palette_max_height: f32,
        dim palette_list_max_height: f32,
        dim palette_list_room: f32,
        /// The slash menu: its width, a row's height, how far below the `/` it opens (a line),
        /// the room it keeps from the window's edge, and how far above the line it opens when
        /// there's no room below.
        dim slash_width: f32,
        dim menu_row_height: f32,
        dim slash_line: f32,
        dim slash_margin: f32,
        dim slash_gap: f32,
    }
}

group! {
    /// Dialogs.
    pub struct DialogTokens {
        /// The app's own dialogs.
        group surface: BoxStyle<C>,
        /// A dialog's width; a confirmation's; a sheet's (the plugin manager).
        dim width: f32,
        dim confirm_width: f32,
        dim sheet_width: f32,
        /// Between a form dialog's parts (it has an input).
        dim form_gap: f32,
        /// A dialog with several fields: its width, the gap between its fields, and between a
        /// field's label and its control.
        dim form_width: f32,
        dim clip_width: f32,
        dim fields_gap: f32,
        dim label_gap: f32,
        /// A path shown as a field (where a new vault goes).
        group location: BoxStyle<C>,
        /// The title row: its icon, and the gap after it.
        value icon: f32,
        dim header_gap: f32,
        /// Between a title and its explanation.
        dim title_gap: f32,
        /// A sheet's header and list.
        dim sheet_header_padding_x: f32,
        dim sheet_header_padding_y: f32,
        dim sheet_header_gap: f32,
        dim sheet_list_padding: f32,
        dim sheet_list_gap: f32,
        /// Between the buttons.
        dim actions_gap: f32,
        /// Room between the window's edge and a dialog; in a window shorter than
        /// `short_window`, `short_margin`.
        dim margin: f32,
        dim short_margin: f32,
        value short_window: f32,
        /// What a dialog's height leaves free in its window, the shortest it gets, and the
        /// shortest its scrolling list gets.
        dim fit_margin: f32,
        dim min_height: f32,
        dim list_min_height: f32,
        /// A form dialog's room (where a new vault goes).
        dim body_padding: f32,
        /// A sheet's tallest, and its list's; the room the list leaves for the sheet's
        /// header, more in a window narrower than `narrow_window` (the header wraps).
        dim sheet_max_height: f32,
        dim sheet_list_max_height: f32,
        dim sheet_header_room: f32,
        dim sheet_header_room_narrow: f32,
        value narrow_window: f32,
    }
}

group! {
    /// A bar across a window: its height, the room at its ends and between its items.
    pub struct BarTokens {
        dim height: f32,
        dim padding_x: f32,
        dim padding_y: f32,
        dim gap: f32,
        color fill,
    }
}

group! {
    /// Toolbars and the bars at a window's top and bottom.
    pub struct ToolbarTokens {
        /// The main window's top bar.
        group top: BarTokens<C>,
        /// The tab and note header row.
        group header: BarTokens<C>,
        /// The formatting bar over a note window's editor, and the table bar over a table.
        group format: BarTokens<C>,
        group table: BarTokens<C>,
        /// A note window's header (its height follows its content).
        group window_header: BarTokens<C>,
        /// The top bar's open tab: its pill's corners and fill.
        value tab_radius: f32,
        color tab_active,
        /// A thin rule between groups of tools.
        value separator_width: f32,
        dim separator_height: f32,
        dim separator_margin: f32,
        color separator,
        /// Between items in a group.
        dim item_gap: f32,
        /// Between the note header's tools, and its file icon and gap.
        dim tools_gap: f32,
        value header_icon: f32,
        dim header_icon_gap: f32,
    }
}

group! {
    /// The status bar.
    pub struct StatusbarTokens {
        group bar: BarTokens<C>,
        /// Between items in its right-hand group.
        dim group_gap: f32,
        /// Its chips.
        group chip: ChipTokens<C>,
        /// The sync dot.
        value dot: f32,
        color agent_fill,
    }
}

plain_group! {
    /// A notice across the top of a pane.
    pub struct BannerTokens {
        dim padding_x: f32,
        dim padding_y: f32,
        dim gap: f32,
        dim icon_gap: f32,
        value icon: f32,
        /// A slimmer banner (the trust notice) and the gap between its buttons.
        dim slim_padding_y: f32,
        dim actions_gap: f32,
    }
}

group! {
    /// A card: a box on a pane.
    pub struct CardTokens {
        /// A card with a firmer edge (a plugin in the manager, a plugin block).
        group strong: BoxStyle<C>,
        /// A card saying there is nothing here yet.
        group empty: BoxStyle<C>,
        /// A card that stands out (a pending change).
        color accent_border,
        /// The selected card.
        color selected_fill,
        color selected_border,
        /// Between cards' title and its tags.
        dim header_gap: f32,
        dim title_gap: f32,
    }
}

group! {
    /// The source editor.
    pub struct EditorTokens {
        color bg,
        /// The bar of find and replace.
        dim find_padding_x: f32,
        dim find_padding_y: f32,
        dim find_gap: f32,
        /// Line numbers' width and indent.
        /// The match count's width, and the find field's.
        dim find_count_width: f32,
        dim find_input_width: f32,
        dim replace_indent: f32,
        /// Whether the line numbers' strip runs the editor's full height, not just to its last
        /// line.
        value gutter_full_height: bool,
    }
}

group! {
    /// The rendered note.
    pub struct PreviewTokens {
        color bg,
        dim padding_x: f32,
        dim padding_y: f32,
        dim gap: f32,
        /// A note's text column.
        value prose_width: f32,
        /// The rule under level-1 and level-2 headings, and its width.
        color h1_rule,
        value h1_rule_width: f32,
        color h2_rule,
        value h2_rule_width: f32,
        /// Diagrams in notes.
        value diagram_min_scale: f32,
        /// A note's properties and tags.
        group properties: BoxStyle<C>,
        group property: BoxStyle<C>,
        group tag: BoxStyle<C>,
        /// Between the properties and tags in a row.
        dim chip_spacing: f32,
        /// A plugin block's frame.
        group plugin_block: BoxStyle<C>,
        /// Raw HTML or a comment on lines of its own, shown as its text: the block, the
        /// text, and the chip that says which it is.
        group raw_html: BoxStyle<C>,
        color raw_html_text,
        group raw_html_chip: BoxStyle<C>,
        color raw_html_chip_text,
        /// Footnotes under the note.
        dim footnote_gap: f32,
        dim footnote_number_width: f32,
        /// The footnotes' room above (under their rule), between them, and above a number.
        dim footnote_padding_top: f32,
        dim footnote_spacing: f32,
        dim footnote_number_padding_top: f32,
        /// The narrowest a callout's or footnote's text gets.
        dim min_text_width: f32,
    }
}

group! {
    /// Colours for highlighted code. Unset ones follow the text colours, kept legible.
    pub struct SyntaxTokens {
        opt_color keyword,
        opt_color string,
        opt_color number,
        opt_color comment,
        opt_color type_name,
        opt_color function,
        opt_color property,
        opt_color punctuation,
        opt_color heading,
        opt_color link,
    }
}

group! {
    /// The terminal panel.
    pub struct TerminalTokens {
        color fg,
        color bg,
        /// Black, red, green, yellow, blue, magenta, cyan, white, then their bright forms.
        colors ansi: [C; 16],
        color selection,
        color caret,
        /// How far dim text moves toward the background.
        value dim_mix: f32,
        /// The terminal's type: its size and line (a cell's height).
        value font_size: f32,
        value line_height: f32,
        /// Room around the screen.
        dim padding: f32,
        /// Its header row.
        group header: BarTokens<C>,
    }
}

group! {
    /// The note graph.
    pub struct GraphTokens {
        color note,
        color source,
        color missing,
        color site,
        color tag,
        color edge,
        color bg,
        /// Opacity factors: tag and web edges, edges touching the focus, dimmed edges and
        /// nodes, the ring round the open note, a missing note.
        value tag_edge_fade: f32,
        value focus_edge_fade: f32,
        value dim_edge_fade: f32,
        value dim_node_fade: f32,
        value center_ring_fade: f32,
        value missing_fade: f32,
        value edge_width: f32,
        value focus_edge_width: f32,
        /// The label plate behind names.
        value label_fade: f32,
        /// A label away from the focus, at this fraction of its opacity.
        value dim_label_fade: f32,
        dim label_padding_x: f32,
        value label_radius: f32,
        /// The share of the canvas's width (at most 120 points) a fitted graph keeps free right
        /// of its dots, for their labels.
        value label_room: f32,
        /// The pane graph's toolbar, and the vault graph's (sharing the gap).
        dim toolbar_padding_x: f32,
        dim toolbar_padding_y: f32,
        dim toolbar_gap: f32,
        dim vault_toolbar_padding_x: f32,
        dim vault_toolbar_padding_y: f32,
        /// The vault graph's footer (its legend).
        dim footer_height: f32,
    }
}

group! {
    /// Diagrams.
    pub struct DiagramTokens {
        /// A diagram under the pointer.
        color hover,
        /// A diagram window's template bar and its item bar.
        group template_bar: BarTokens<C>,
        group item_bar: BarTokens<C>,
        /// Between the bars' buttons; whether their labels ("Add", "Start from") are in the
        /// buttons' own small medium type, not the body's small; and whether the items are plain
        /// buttons like the templates, not outlined ones.
        dim chip_gap: f32,
        value labels_medium: bool,
        value plain_items: bool,
        /// Room around a drawing in its pane, and beyond that what the pane keeps free on
        /// each side (its split handle); a drawing fits the rest.
        dim padding: f32,
        dim fit_margin: f32,
        /// Room around the message when a source can't be drawn.
        dim message_padding: f32,
    }
}

group! {
    /// One callout kind's colour.
    pub struct CalloutColors {
        color note,
        color tip,
        color important,
        color warning,
        color danger,
        color quote,
    }
}

group! {
    /// `> [!kind]` callouts.
    pub struct CalloutTokens {
        group colors: CalloutColors<C>,
        value radius: f32,
        dim padding_x: f32,
        dim padding_y: f32,
        dim gap: f32,
        dim header_gap: f32,
        value icon: f32,
        value chevron: f32,
        /// The tint and border, as opacities of the callout's colour.
        value fill_alpha: f32,
        value border_alpha: f32,
        value chevron_alpha: f32,
    }
}

group! {
    /// Notes embedded in a note (`![[Note]]`, `![[Note#Heading]]`, `![[Note#^id]]`).
    pub struct EmbedTokens {
        /// The card the embedded part sits in.
        group card: BoxStyle<C>,
        /// The rule down its left edge, and how wide.
        color rule,
        value rule_width: f32,
        /// The header: the source's name, the "Embedded from" label and the icon before them.
        color title,
        color label,
        color icon_color,
        value icon: f32,
        dim header_gap: f32,
        /// A web clip's badge.
        group badge: BoxStyle<C>,
        color badge_text,
        /// A card that can't show its part says why, in this colour.
        color status,
        /// Above "Show all".
        dim fold_gap: f32,
    }
}

group! {
    /// The drawing window.
    pub struct DrawingTokens {
        /// The page drawings are made on, its corners, and its edge.
        color page,
        value page_radius: f32,
        color page_edge,
        /// Whether the chosen tool sits on a plate of `tool_on`, like the chosen line width,
        /// rather than being drawn as a pressed button.
        value tool_plate: bool,
        /// How much of a stroke's colour fills a closed shape.
        value fill_alpha: f32,
        /// A pressed tool's fill.
        color tool_on,
        value tool_radius: f32,
        /// A colour swatch, its edge, and its edge when chosen.
        value swatch: f32,
        value swatch_border: f32,
        value swatch_chosen_border: f32,
        /// A swatch's cell, and a line width's (wider).
        dim cell: f32,
        dim width_cell: f32,
        /// A line width's sample: its length, its thickest, its corners.
        dim sample_length: f32,
        value sample_max: f32,
        value sample_radius: f32,
        /// The rule between groups of tools.
        dim separator_height: f32,
        dim separator_margin: f32,
        /// The toolbar.
        group bar: BarTokens<C>,
        /// The smallest the canvas gets.
        dim canvas_min_height: f32,
        /// The footer's room above and below.
        dim footer_padding_y: f32,
    }
}

group! {
    /// What plugins' panels and blocks are drawn with.
    pub struct PluginUiTokens {
        /// A card, and an accent card's fill and edge.
        group card: BoxStyle<C>,
        color card_accent_fill,
        color card_accent_border,
        /// A badge.
        dim badge_padding_x: f32,
        dim badge_padding_y: f32,
        value badge_radius: f32,
        color badge_accent_fill,
        color badge_accent_border,
        /// A label and its value.
        dim row_gap: f32,
        /// A progress bar.
        dim progress_gap: f32,
        dim progress_height: f32,
        value progress_radius: f32,
        /// A divider.
        color divider,
        /// A list item.
        group list_item: BoxStyle<C>,
        /// Pictures in a block.
        value image_radius: f32,
        /// Between a column's or row's parts when the plugin names no gap.
        dim gap: f32,
    }
}

group! {
    /// The agent pane and the agent's settings.
    pub struct AgentTokens {
        /// A quiet note box (no edge).
        group note: BoxStyle<C>,
        /// A folder agents may change, and the room at its right end (for its button).
        group folder_row: BoxStyle<C>,
        dim folder_row_padding_right: f32,
        /// A suggested folder to add.
        group suggestion: BoxStyle<C>,
        /// The running dot in the header.
        value status_dot: f32,
        value status_dot_radius: f32,
        /// Between the dot and the agent's name.
        dim status_gap: f32,
        /// The rule over the agent's thinking.
        value thought_rule: f32,
        /// Between a permission's buttons and the note under them.
        dim choices_gap: f32,
        /// A choice of agent.
        group choice: BoxStyle<C>,
        /// A card in the transcript; its edge is its accent at this opacity.
        group card: BoxStyle<C>,
        value card_border_alpha: f32,
        /// The user's own message.
        group bubble: BoxStyle<C>,
        /// A tool's kind beside its name.
        dim kind_tag_padding_x: f32,
        value kind_tag_radius: f32,
        /// A tool call's raw input.
        group raw: BoxStyle<C>,
        dim raw_max_height: f32,
        /// A proposed change's diff (its padding_y is below it only).
        group diff: BoxStyle<C>,
        /// The settings and setup bodies: their room and between their parts.
        dim body_padding: f32,
        dim body_gap: f32,
        /// The transcript: its room and between its items.
        dim transcript_padding: f32,
        dim transcript_gap: f32,
        /// The composer's room.
        dim composer_padding: f32,
        /// The tallest the list of changed notes gets before it scrolls.
        dim changes_max_height: f32,
    }
}

group! {
    /// The welcome screen, shown with no vault open.
    pub struct WelcomeTokens {
        /// The card in the middle, and its width.
        group card: BoxStyle<C>,
        dim width: f32,
        /// The app's mark beside its name.
        dim header_gap: f32,
        value logo: f32,
        value logo_radius: f32,
        color logo_fill,
        color logo_border,
        value logo_icon: f32,
        dim title_gap: f32,
        /// The recent vaults.
        dim recent_gap: f32,
        group recent_row: BoxStyle<C>,
        value recent_icon: f32,
        /// The buttons: between them, and their icons.
        dim actions_gap: f32,
        value action_icon: f32,
        /// Whether Open Demo Vault sits in the row of the other buttons, at their size, not on a
        /// line of its own.
        value actions_in_row: bool,
        /// Room around the card.
        dim padding: f32,
        /// Whether an open vault with no note open shows a dashboard of cards (recent notes,
        /// quick actions, the vault's numbers and tags) in place of an empty editor.
        value dashboard: bool,
        /// The dashboard: its widest, the gaps between its cards, a card, a quick action's
        /// tile, a number's size, and a recent note's row.
        dim dashboard_width: f32,
        dim dashboard_gap: f32,
        group tile: BoxStyle<C>,
        group action: BoxStyle<C>,
        value tile_icon: f32,
        group stat_icon_box: BoxStyle<C>,
        value stat_font_size: f32,
        value stat_weight: f32,
        group note_row: BoxStyle<C>,
        /// The activity chart: how tall its bars may get, their corners and the gap between
        /// them, a day's bar, today's, and the track an empty day shows.
        dim chart_height: f32,
        value chart_bar_radius: f32,
        dim chart_gap: f32,
        color chart_bar,
        color chart_bar_today,
        color chart_track,
    }
}

group! {
    /// The backlinks and outgoing links lists.
    pub struct LinkTokens {
        /// Between a list's heading and its items.
        dim list_gap: f32,
        /// A note linking here.
        group backlink: BoxStyle<C>,
        /// Between a backlink's title and its source.
        dim title_gap: f32,
        /// A link out of this note.
        group outgoing: BoxStyle<C>,
    }
}

group! {
    /// The Appearance window.
    pub struct AppearanceTokens {
        /// The settings column's widest.
        dim content_width: f32,
        /// Between the window's sections, and between a section's title and its body.
        dim section_gap: f32,
        dim heading_gap: f32,
        /// A theme card: its width, its mock-up's height, the gap between cards.
        dim card_width: f32,
        dim mock_height: f32,
        dim card_gap: f32,
        /// An accent swatch's side.
        value swatch: f32,
        /// A setting's label column, and a text field's width.
        dim label_width: f32,
        dim field_width: f32,
        /// Every segmented control's width (0: each as wide as its own labels need).
        value segment_width: f32,
        /// The chosen segment's fill in the dark mode.
        color segment_indicator,
        /// Whether every control, the accent swatches and the snippets' switches too, starts
        /// in the column right of the labels.
        value controls_aligned: bool,
    }
}

plain_group! {
    /// The Customize window: every value of a theme or a snippet, by group, to edit.
    pub struct CustomizeTokens {
        /// The column of groups on the left.
        dim nav_width: f32,
        /// A value's row, as tall as its controls; and a group's heading row.
        dim row_height: f32,
        dim heading_height: f32,
        /// A row's key column, and its value column.
        dim key_width: f32,
        dim value_width: f32,
        /// A number's field, beside its range or the steps of its scale.
        dim number_width: f32,
        /// A colour's (or a font's) field, and the steps a corner radius may name.
        dim field_width: f32,
        dim steps_width: f32,
        /// A colour's swatch, beside its field.
        value swatch: f32,
        /// The theme in miniature, under the groups: its width and height.
        dim preview_width: f32,
        dim preview_height: f32,
    }
}

plain_group! {
    /// The review and agent activity windows.
    pub struct ReviewTokens {
        /// A notice on a change (not undone, can't be applied, changed since shown); its colours
        /// come from the state it reports.
        dim notice_padding_x: f32,
        dim notice_padding_y: f32,
        dim notice_gap: f32,
        value notice_radius: f32,
        /// An entry in the activity log.
        dim entry_padding_x: f32,
        dim entry_padding_y: f32,
        dim entry_gap: f32,
        value entry_radius: f32,
        /// The bar beside the selected change.
        value selected_marker: f32,
        /// The room above "all answered".
        dim answered_top: f32,
        /// How far a refusal's reason is toned down toward muted text.
        value reason_mix: f32,
        /// How far added and removed lines' tints are mixed into the sidebar.
        value diff_tint_mix: f32,
        /// The list of changes beside a diff, and a diff's line numbers.
        dim list_width: f32,
        dim line_number_width: f32,
        /// Below this width the list goes above the diff, this tall.
        value narrow_width: f32,
        dim narrow_list_height: f32,
        /// The activity window's time and source columns, and the gap between its columns.
        dim activity_time_width: f32,
        dim activity_source_width: f32,
        dim activity_row_gap: f32,
        /// Above a change's header in a diff: the first, then the rest.
        dim hunk_first_top: f32,
        dim hunk_top: f32,
    }
}

group! {
    /// A non-note file shown in place of the editor (a table, a PDF, any file).
    pub struct FileViewTokens {
        /// A table's alternate rows.
        color table_stripe,
        /// A PDF page: its widest and its corners.
        dim page_max_width: f32,
        value page_radius: f32,
        /// The details card for a file with no preview.
        group details: BoxStyle<C>,
        dim details_width: f32,
        value details_icon: f32,
    }
}

group! {
    /// The left sidebar: the vault header, the file tree's panel and search results.
    pub struct SidebarTokens {
        /// The vault header row.
        dim header_padding_x: f32,
        dim header_padding_top: f32,
        dim header_padding_bottom: f32,
        dim header_gap: f32,
        /// The vault switcher button (pulled left by its own padding, so its text lines up).
        group switcher: BoxStyle<C>,
        value switcher_icon: f32,
        /// The room around the sidebar's tabs and their content.
        dim inset: f32,
        dim inset_bottom: f32,
        /// A panel's body (files, search, tags): its room and the gap between its parts.
        dim body_padding: f32,
        dim body_gap: f32,
        /// Search results: between files, within a file, and one matching line.
        dim result_spacing: f32,
        dim result_gap: f32,
        dim result_title_gap: f32,
        value result_icon: f32,
        group hit: BoxStyle<C>,
        value hit_line_width: f32,
        /// A plugin's panel in the sidebar: its room and between its parts.
        dim plugin_padding: f32,
        dim plugin_gap: f32,
    }
}

group! {
    /// Frosted glass: card panes and overlays that let a gradient page show through them,
    /// blurred, under a bright rim. A theme without glass (Classic, Modern) leaves every value
    /// off: no page gradient, no blur and no rim, so it draws exactly as flat colour.
    ///
    /// The glass itself is the panes' own fills (`surface.editor`, `surface.sidebar`,
    /// `popover.palette.fill`…) set translucent: these values say what shows through them.
    /// When the system asks to reduce transparency, the page is `solid` instead of the
    /// gradient, nothing is blurred, and every translucent surface is made opaque over `solid`
    /// ([`Tokens::solidified`]).
    pub struct GlassTokens {
        /// The page behind card panes, as gradient layers painted in order over `panel.page`
        /// (the first usually opaque, the rest soft radial glows); none paints the page's
        /// colour alone.
        gradients page: Vec<crate::Gradient<C>>,
        /// The page's flat colour under reduced transparency, which translucent surfaces are
        /// made opaque over.
        color solid,
        /// How much card panes blur what is behind them (a Gaussian's deviation, in points);
        /// 0 blurs nothing.
        value blur: f32,
        /// The blur behind the editor's pane, apart from the others' as it redraws as you
        /// type; 0 blurs nothing.
        value editor_blur: f32,
        /// The blur behind popovers, the command palette and dialogs.
        value overlay_blur: f32,
        /// How vivid what shows through the glass is: 1 as it is, more to deepen its colour.
        value saturate: f32,
        /// The glass's rim at the top, where it is lit: a hairline fading to `edge_low` at
        /// the bottom.
        color edge,
        /// The rim's colour at the bottom.
        color edge_low,
        /// How wide the rim is, in points; 0 draws no rim (card panes keep their own edge).
        value edge_width: f32,
        /// The accent as a gradient, for what the views paint with one (the dashboard's
        /// figures and chart); none uses the flat accent.
        gradients accent: Vec<crate::Gradient<C>>,
    }
}

// ---------------------------------------------------------------------------------------------

/// Every design value of one theme in one mode.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tokens<C = crate::Rgba> {
    /// The theme's name.
    pub name: String,
    pub dark: bool,

    pub palette: Palette<C>,

    pub surface: Surfaces<C>,
    pub fill: Fills<C>,
    pub text: TextColors<C>,
    pub icon: IconColors<C>,
    pub border: Borders<C>,
    pub accent: Accent<C>,
    pub interaction: Interaction<C>,
    pub states: States<C>,
    pub selection: Selection<C>,
    pub find: Find<C>,
    pub wikilinks: Wikilinks<C>,

    pub radius: RadiusScale,
    pub space: SpaceScale,
    pub density: Density,
    /// Hairline borders.
    pub border_width: f32,
    pub icon_size: IconScale,
    pub elevation: Elevation<C>,
    pub typography: Typography,
    pub motion: Motion,

    pub button: ButtonTokens,
    pub field: FieldTokens,
    pub card: CardTokens<C>,
    pub row: RowTokens<C>,
    pub tree_row: TreeRowTokens<C>,
    pub chip: ChipTokens<C>,
    pub pill: PillTokens<C>,
    pub panel: PanelTokens<C>,
    pub glass: GlassTokens<C>,
    pub popover: PopoverTokens<C>,
    pub dialog: DialogTokens<C>,
    pub toolbar: ToolbarTokens<C>,
    pub statusbar: StatusbarTokens<C>,
    pub banner: BannerTokens,
    pub editor: EditorTokens<C>,
    pub preview: PreviewTokens<C>,
    pub syntax: SyntaxTokens<C>,
    pub terminal: TerminalTokens<C>,
    pub graph: GraphTokens<C>,
    pub diagram: DiagramTokens<C>,
    pub callout: CalloutTokens<C>,
    pub embed: EmbedTokens<C>,
    pub drawing: DrawingTokens<C>,
    pub sidebar: SidebarTokens<C>,
    pub file_view: FileViewTokens<C>,
    pub review: ReviewTokens,
    pub appearance: AppearanceTokens<C>,
    pub customize: CustomizeTokens,
    pub links: LinkTokens<C>,
    pub welcome: WelcomeTokens<C>,
    pub plugin_ui: PluginUiTokens<C>,
    pub agent: AgentTokens<C>,
    pub controls: ControlTokens,
}

impl<C: Copy> Tokens<C> {
    /// The same tokens at their density: every spacing and size scaled by
    /// [`Density::factor`] (to whole points), and `density` then Regular, so it applies once.
    /// Strokes, corners, icons, type and amounts keep their values. The UI resolves a theme
    /// through this.
    pub fn densified(&self) -> Self
    where
        C: Clone,
    {
        let k = self.density.factor();
        Tokens {
            name: self.name.clone(),
            dark: self.dark,
            palette: self.palette.densified(k),
            surface: self.surface.densified(k),
            fill: self.fill.densified(k),
            text: self.text.densified(k),
            icon: self.icon.densified(k),
            border: self.border.densified(k),
            accent: self.accent.densified(k),
            interaction: self.interaction.densified(k),
            states: self.states.densified(k),
            selection: self.selection.densified(k),
            find: self.find.densified(k),
            wikilinks: self.wikilinks.densified(k),
            radius: self.radius,
            space: self.space.densified(k),
            density: Density::Regular,
            border_width: self.border_width,
            icon_size: self.icon_size,
            elevation: self.elevation.clone(),
            typography: self.typography.clone(),
            motion: self.motion,
            button: self.button.densified(k),
            field: self.field.densified(k),
            card: self.card.densified(k),
            row: self.row.densified(k),
            tree_row: self.tree_row.densified(k),
            chip: self.chip.densified(k),
            pill: self.pill.densified(k),
            panel: self.panel.densified(k),
            glass: self.glass.densified(k),
            popover: self.popover.densified(k),
            dialog: self.dialog.densified(k),
            toolbar: self.toolbar.densified(k),
            statusbar: self.statusbar.densified(k),
            banner: self.banner.densified(k),
            editor: self.editor.densified(k),
            preview: self.preview.densified(k),
            syntax: self.syntax.densified(k),
            terminal: self.terminal.densified(k),
            graph: self.graph.densified(k),
            diagram: self.diagram.densified(k),
            callout: self.callout.densified(k),
            embed: self.embed.densified(k),
            drawing: self.drawing.densified(k),
            sidebar: self.sidebar.densified(k),
            file_view: self.file_view.densified(k),
            review: self.review.densified(k),
            appearance: self.appearance.densified(k),
            customize: self.customize.densified(k),
            links: self.links.densified(k),
            welcome: self.welcome.densified(k),
            agent: self.agent.densified(k),
            controls: self.controls.densified(k),
            plugin_ui: self.plugin_ui.densified(k),
        }
    }

    /// The same tokens with every colour passed through `f` (to the UI's own colour type).
    pub fn map_colors<D: Copy>(&self, mut f: impl FnMut(C) -> D) -> Tokens<D> {
        let f = &mut f;
        Tokens {
            name: self.name.clone(),
            dark: self.dark,
            palette: self.palette.map_colors(f),
            surface: self.surface.map_colors(f),
            fill: self.fill.map_colors(f),
            text: self.text.map_colors(f),
            icon: self.icon.map_colors(f),
            border: self.border.map_colors(f),
            accent: self.accent.map_colors(f),
            interaction: self.interaction.map_colors(f),
            states: self.states.map_colors(f),
            selection: self.selection.map_colors(f),
            find: self.find.map_colors(f),
            wikilinks: self.wikilinks.map_colors(f),
            radius: self.radius,
            space: self.space,
            density: self.density,
            border_width: self.border_width,
            icon_size: self.icon_size,
            elevation: self.elevation.map_colors(f),
            typography: self.typography.clone(),
            motion: self.motion,
            button: self.button.map_colors(f),
            field: self.field.map_colors(f),
            card: self.card.map_colors(f),
            row: self.row.map_colors(f),
            tree_row: self.tree_row.map_colors(f),
            chip: self.chip.map_colors(f),
            pill: self.pill.map_colors(f),
            panel: self.panel.map_colors(f),
            glass: self.glass.map_colors(f),
            popover: self.popover.map_colors(f),
            dialog: self.dialog.map_colors(f),
            toolbar: self.toolbar.map_colors(f),
            statusbar: self.statusbar.map_colors(f),
            banner: self.banner.map_colors(f),
            editor: self.editor.map_colors(f),
            preview: self.preview.map_colors(f),
            syntax: self.syntax.map_colors(f),
            terminal: self.terminal.map_colors(f),
            graph: self.graph.map_colors(f),
            diagram: self.diagram.map_colors(f),
            callout: self.callout.map_colors(f),
            embed: self.embed.map_colors(f),
            drawing: self.drawing.map_colors(f),
            sidebar: self.sidebar.map_colors(f),
            file_view: self.file_view.map_colors(f),
            review: self.review.map_colors(f),
            appearance: self.appearance.map_colors(f),
            customize: self.customize.map_colors(f),
            links: self.links.map_colors(f),
            welcome: self.welcome.map_colors(f),
            agent: self.agent.map_colors(f),
            controls: self.controls.map_colors(f),
            plugin_ui: self.plugin_ui.map_colors(f),
        }
    }

    /// Spacing step `s`, after density.
    pub fn sp(&self, s: crate::Space) -> f32 {
        self.space.get(s) * self.density.factor()
    }

    /// Radius step `r`.
    pub fn r(&self, r: crate::R) -> f32 {
        self.radius.get(r)
    }

    /// Icon size step `s`.
    pub fn icon_px(&self, s: crate::IconSize) -> f32 {
        self.icon_size.get(s)
    }
}
