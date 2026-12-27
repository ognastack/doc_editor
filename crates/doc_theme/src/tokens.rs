//! The design values, in three tiers: a palette of named colours, what colours mean
//! (surfaces, text, borders, states…), and the parts of the app built from them (rows, cards,
//! dialogs, the status bar…). Each part has its own values even where they match another's,
//! so a theme can change one role without moving the rest.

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
        color bg,
        color caret,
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
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ControlBox {
    pub height: f32,
    pub padding_x: f32,
    pub radius: f32,
    pub icon: f32,
}

/// The toolkit's control sizes, smallest first: mini, small, regular, large, extra large.
pub type BySize<T> = [T; 5];

plain_group! {
    /// Push buttons and icon buttons.
    pub struct ButtonTokens {
        /// Push buttons by size.
        value sizes: BySize<ControlBox>,
        /// Square icon buttons by size (`height` is the side; `padding_x` is unused).
        value icon_sizes: BySize<ControlBox>,
    }
}

plain_group! {
    /// Text fields.
    pub struct FieldTokens {
        value height: f32,
        value large_height: f32,
        value padding_x: f32,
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
        value padding_x: f32,
        value padding_y: f32,
        /// Between the box's children.
        value gap: f32,
    }
}

group! {
    /// A row in a list (palette results, switchers, pickers).
    pub struct RowTokens {
        value radius: f32,
        value padding_x: f32,
        value padding_y: f32,
        /// Between the row's leading group and its trailing text.
        value gap: f32,
        /// Between the icon and the label.
        value inner_gap: f32,
        /// Between rows.
        value spacing: f32,
        /// Between a title and its second line.
        value line_gap: f32,
        /// The selected row's fill.
        color selected_fill,
        value icon: f32,
    }
}

group! {
    /// A row in a sidebar tree (tags, outline).
    pub struct TreeRowTokens {
        value radius: f32,
        value padding_left: f32,
        value padding_right: f32,
        value padding_y: f32,
        value child_padding_y: f32,
        value gap: f32,
        /// Indent per level.
        value indent: f32,
        /// Extra indent of a tag's notes under it.
        value child_indent: f32,
        /// Between rows.
        value spacing: f32,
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
        value padding_x: f32,
        value padding_y: f32,
        value gap: f32,
        value icon: f32,
        color fill,
        /// A chip that stands out (a plugin's command).
        color accent_fill,
        color border,
        /// A quieter edge (a plugin's capabilities).
        color soft_border,
        value border_width: f32,
        /// Between chips in a row.
        value spacing: f32,
    }
}

group! {
    /// Round-ended labels (statuses, tags).
    pub struct PillTokens {
        value radius: f32,
        value padding_x: f32,
        value padding_y: f32,
        value gap: f32,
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

plain_group! {
    /// Side panes (backlinks, tags, agent, graph).
    pub struct PanelTokens {
        value style: PanelStyle,
        /// Room between card panes and the window's edge (0 when flat).
        value gutter: f32,
        /// A pane's header row.
        value header_height: f32,
        value header_padding_x: f32,
        value header_gap: f32,
        /// Inside the pane.
        value padding: f32,
        value gap: f32,
        /// Between sections.
        value section_gap: f32,
        /// An empty pane's message.
        value empty_padding: f32,
    }
}

group! {
    /// Popovers, the command palette and the slash menu.
    pub struct PopoverTokens {
        /// The toolkit's popover width limits and border.
        value min_width: f32,
        value max_width: f32,
        value border_width: f32,
        /// The command palette and switchers.
        group palette: BoxStyle<C>,
        value palette_width: f32,
        /// Room around the palette's list.
        value list_padding: f32,
        /// Room between the window's edge and the palette.
        value margin_x: f32,
        /// The slash menu.
        group menu: BoxStyle<C>,
        value menu_row_radius: f32,
        value menu_row_padding_x: f32,
        value menu_row_gap: f32,
        /// A small floating box (hints, an inline toolbar).
        group tip: BoxStyle<C>,
    }
}

group! {
    /// Dialogs.
    pub struct DialogTokens {
        /// The toolkit's dialogs.
        value kit_radius: f32,
        value kit_padding: f32,
        /// The app's own dialogs.
        group surface: BoxStyle<C>,
        /// A dialog's width; a confirmation's; a sheet's (the plugin manager).
        value width: f32,
        value confirm_width: f32,
        value sheet_width: f32,
        /// Between a form dialog's parts (it has an input).
        value form_gap: f32,
        /// A dialog with several fields: its width, the gap between its fields, and between a
        /// field's label and its control.
        value form_width: f32,
        value clip_width: f32,
        value fields_gap: f32,
        value label_gap: f32,
        /// A path shown as a field (where a new vault goes).
        group location: BoxStyle<C>,
        /// The title row: its icon, and the gap after it.
        value icon: f32,
        value header_gap: f32,
        /// Between a title and its explanation.
        value title_gap: f32,
        /// A sheet's header and list.
        value sheet_header_padding_x: f32,
        value sheet_header_padding_y: f32,
        value sheet_header_gap: f32,
        value sheet_list_padding: f32,
        value sheet_list_gap: f32,
        /// Between the buttons.
        value actions_gap: f32,
        /// Room between the window's edge and a dialog.
        value margin: f32,
        /// The toolkit's menus' rows.
        value menu_row_height: f32,
        value menu_row_radius: f32,
    }
}

group! {
    /// A bar across a window: its height, the room at its ends and between its items.
    pub struct BarTokens {
        value height: f32,
        value padding_x: f32,
        value padding_y: f32,
        value gap: f32,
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
        /// The formatting toolbar.
        group format: BarTokens<C>,
        /// Extra windows' header and their action row.
        group window_header: BarTokens<C>,
        group window_actions: BarTokens<C>,
        /// A thin rule between groups of tools.
        value separator_width: f32,
        value separator_height: f32,
        value separator_margin: f32,
        color separator,
        /// Between items in a group.
        value item_gap: f32,
        /// Between the note header's tools, and its file icon and gap.
        value tools_gap: f32,
        value header_icon: f32,
        value header_icon_gap: f32,
    }
}

group! {
    /// The status bar.
    pub struct StatusbarTokens {
        group bar: BarTokens<C>,
        /// Between items in its right-hand group.
        value group_gap: f32,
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
        value padding_x: f32,
        value padding_y: f32,
        value gap: f32,
        value icon_gap: f32,
        value icon: f32,
        /// A slimmer banner (the trust notice) and the gap between its buttons.
        value slim_padding_y: f32,
        value actions_gap: f32,
    }
}

group! {
    /// A card: a box on a pane.
    pub struct CardTokens {
        group surface: BoxStyle<C>,
        /// A card with a firmer edge (a plugin in the manager, a plugin block).
        group strong: BoxStyle<C>,
        /// A card saying there is nothing here yet.
        group empty: BoxStyle<C>,
        /// A card that stands out (a pending change).
        color accent_border,
        /// The selected card.
        color selected_fill,
        color selected_border,
        /// A quieter edge.
        color border_soft,
        /// Between cards' title and its tags.
        value header_gap: f32,
        value title_gap: f32,
    }
}

group! {
    /// The source editor.
    pub struct EditorTokens {
        color bg,
        /// The bar of find and replace.
        value find_padding_x: f32,
        value find_padding_y: f32,
        value find_gap: f32,
        /// Line numbers' width and indent.
        value gutter_min_width: f32,
        value replace_indent: f32,
    }
}

group! {
    /// The rendered note.
    pub struct PreviewTokens {
        color bg,
        value padding_x: f32,
        value padding_y: f32,
        value gap: f32,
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
        value chip_spacing: f32,
        /// A plugin block's frame.
        group plugin_block: BoxStyle<C>,
        /// Footnotes under the note.
        value footnote_gap: f32,
        value footnote_number_width: f32,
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
        value label_padding_x: f32,
        value label_radius: f32,
    }
}

group! {
    /// Diagrams.
    pub struct DiagramTokens {
        /// A diagram under the pointer.
        color hover,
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
        value padding_x: f32,
        value padding_y: f32,
        value gap: f32,
        value header_gap: f32,
        value icon: f32,
        value chevron: f32,
        /// The tint and border, as opacities of the callout's colour.
        value fill_alpha: f32,
        value border_alpha: f32,
        value chevron_alpha: f32,
    }
}

group! {
    /// The drawing window.
    pub struct DrawingTokens {
        /// The page drawings are made on.
        color page,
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
        value cell: f32,
        value width_cell: f32,
        /// A line width's sample: its length, its thickest, its corners.
        value sample_length: f32,
        value sample_max: f32,
        value sample_radius: f32,
        /// The rule between groups of tools.
        value separator_height: f32,
        value separator_margin: f32,
        /// The toolbar.
        group bar: BarTokens<C>,
        /// The smallest the canvas gets.
        value canvas_min_height: f32,
        /// The footer's room above and below.
        value footer_padding_y: f32,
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
        value badge_padding_x: f32,
        value badge_padding_y: f32,
        value badge_radius: f32,
        color badge_accent_fill,
        color badge_accent_border,
        /// A label and its value.
        value row_gap: f32,
        /// A progress bar.
        value progress_gap: f32,
        value progress_height: f32,
        value progress_radius: f32,
        /// A divider.
        color divider,
        /// A list item.
        group list_item: BoxStyle<C>,
        /// Pictures in a block.
        value image_radius: f32,
    }
}

group! {
    /// The agent pane and the agent's settings.
    pub struct AgentTokens {
        /// A quiet note box (no edge).
        group note: BoxStyle<C>,
        /// A folder agents may change, and the room at its right end (for its button).
        group folder_row: BoxStyle<C>,
        value folder_row_padding_right: f32,
        /// A suggested folder to add.
        group suggestion: BoxStyle<C>,
        /// The running dot in the header.
        value status_dot: f32,
        value status_dot_radius: f32,
        /// Between the dot and the agent's name.
        value status_gap: f32,
        /// The rule over the agent's thinking.
        value thought_rule: f32,
        /// Between a permission's buttons and the note under them.
        value choices_gap: f32,
        /// A choice of agent.
        group choice: BoxStyle<C>,
        /// A card in the transcript; its edge is its accent at this opacity.
        group card: BoxStyle<C>,
        value card_border_alpha: f32,
        /// The user's own message.
        group bubble: BoxStyle<C>,
        /// A tool's kind beside its name.
        value kind_tag_padding_x: f32,
        value kind_tag_radius: f32,
        /// A tool call's raw input.
        group raw: BoxStyle<C>,
        value raw_max_height: f32,
        /// A proposed change's diff (its padding_y is below it only).
        group diff: BoxStyle<C>,
    }
}

group! {
    /// The welcome screen, shown with no vault open.
    pub struct WelcomeTokens {
        /// The card in the middle, and its width.
        group card: BoxStyle<C>,
        value width: f32,
        /// The app's mark beside its name.
        value header_gap: f32,
        value logo: f32,
        value logo_radius: f32,
        color logo_fill,
        color logo_border,
        value logo_icon: f32,
        value title_gap: f32,
        /// The recent vaults.
        value recent_gap: f32,
        group recent_row: BoxStyle<C>,
        value recent_icon: f32,
        /// The buttons: between them, and their icons.
        value actions_gap: f32,
        value action_icon: f32,
    }
}

group! {
    /// The backlinks and outgoing links lists.
    pub struct LinkTokens {
        /// Between a list's heading and its items.
        value list_gap: f32,
        /// A note linking here.
        group backlink: BoxStyle<C>,
        /// Between a backlink's title and its source.
        value title_gap: f32,
        /// A link out of this note.
        group outgoing: BoxStyle<C>,
    }
}

plain_group! {
    /// The review and agent activity windows.
    pub struct ReviewTokens {
        /// A notice on a change (not undone, can't be applied, changed since shown); its colours
        /// come from the state it reports.
        value notice_padding_x: f32,
        value notice_padding_y: f32,
        value notice_gap: f32,
        value notice_radius: f32,
        /// An entry in the activity log.
        value entry_padding_x: f32,
        value entry_padding_y: f32,
        value entry_gap: f32,
        value entry_radius: f32,
        /// The bar beside the selected change.
        value selected_marker: f32,
        /// The room above "all answered".
        value answered_top: f32,
        /// How far a refusal's reason is toned down toward muted text.
        value reason_mix: f32,
        /// How far added and removed lines' tints are mixed into the sidebar.
        value diff_tint_mix: f32,
    }
}

group! {
    /// A non-note file shown in place of the editor (a table, a PDF, any file).
    pub struct FileViewTokens {
        /// A table's alternate rows.
        color table_stripe,
        /// A PDF page: its widest and its corners.
        value page_max_width: f32,
        value page_radius: f32,
        /// The details card for a file with no preview.
        group details: BoxStyle<C>,
        value details_width: f32,
        value details_icon: f32,
    }
}

group! {
    /// The left sidebar: the vault header, the file tree's panel and search results.
    pub struct SidebarTokens {
        /// The vault header row.
        value header_padding_x: f32,
        value header_padding_top: f32,
        value header_padding_bottom: f32,
        value header_gap: f32,
        /// The vault switcher button (pulled left by its own padding, so its text lines up).
        group switcher: BoxStyle<C>,
        value switcher_icon: f32,
        /// The room around the sidebar's tabs and their content.
        value inset: f32,
        value inset_bottom: f32,
        /// A panel's body (files, search, tags): its room and the gap between its parts.
        value body_padding: f32,
        value body_gap: f32,
        /// Search results: between files, within a file, and one matching line.
        value result_spacing: f32,
        value result_gap: f32,
        value result_title_gap: f32,
        value result_icon: f32,
        group hit: BoxStyle<C>,
        value hit_line_width: f32,
    }
}

// ---------------------------------------------------------------------------------------------

/// Every design value of one theme in one mode.
#[derive(Clone, Debug, PartialEq)]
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
    pub panel: PanelTokens,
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
    pub drawing: DrawingTokens<C>,
    pub sidebar: SidebarTokens<C>,
    pub file_view: FileViewTokens<C>,
    pub review: ReviewTokens,
    pub links: LinkTokens<C>,
    pub welcome: WelcomeTokens<C>,
    pub plugin_ui: PluginUiTokens<C>,
    pub agent: AgentTokens<C>,
}

impl<C: Copy> Tokens<C> {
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
            drawing: self.drawing.map_colors(f),
            sidebar: self.sidebar.map_colors(f),
            file_view: self.file_view.map_colors(f),
            review: self.review.map_colors(f),
            links: self.links.map_colors(f),
            welcome: self.welcome.map_colors(f),
            agent: self.agent.map_colors(f),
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
