#pragma once
#ifndef PREVIEW_ROOT
#define PREVIEW_ROOT APP_STATE
#endif

// Page numbers in the interface start at 1. Both the grid and mask use
// zero-based source indices, independent of the current screen.
static bool marked(const struct page_set *set, unsigned i) {
  return (set->bits[i / 4] & (1u << (i % 4))) != 0;
}
static void toggle_page(struct page_set *set, unsigned i) {
  if (marked(set, i))
    set->count--;
  else
    set->count++;
  set->bits[i / 4] ^= 1u << (i % 4);
}
static unsigned first_marked(const struct page_set *set) {
  if (set->count)
    for (unsigned i = 0; i < u.export_pages; i++)
      if (marked(set, i))
        return i + 1;
  return 0;
}
static void page_caption(void) {
  char caption[100];
  unsigned count = picker.saved.count;
  if (count && count < u.export_pages) {
    snprintf(caption, sizeof caption, T(send_selected), count);
    if (count <= 3) {
      char numbers[60] = "";
      for (unsigned i = 0; i < u.export_pages; i++)
        if (marked(&picker.saved, i)) {
          size_t n = strlen(numbers);
          snprintf(numbers + n, sizeof numbers - n, "%s%u", n ? "、" : "",
                   i + 1);
        }
      snprintf(picker.range, sizeof picker.range, T(page_list), numbers);
    } else {
      snprintf(picker.range, sizeof picker.range, T(selected_of), count,
               u.export_pages);
    }
  } else {
    snprintf(caption, sizeof caption, T(send_all), u.export_pages);
    snprintf(picker.range, sizeof picker.range, T(all_pages), u.export_pages);
  }
  setlabel(u.primary, !u.export_pending ? T(choose_files)
                      : u.export_book   ? T(book)
                                        : caption);
  redraw(picker.open);
}
static void clear_preview(void) {
  for (int i = 0; i < PAGE_TILES; i++) {
    if (picker.images[i])
      c.surface_destroy(picker.images[i]);
    picker.images[i] = NULL;
  }
  picker.loading = false;
}
static void picker_preview(const Packet *p) {
  if (u.page != PAGE_PICKER || number(p, "serial") != picker.serial ||
      !picker.loading)
    return;
  picker.loading = false;
  const char *token = STR(p, "token");
  const char *letters =
      "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
  bool valid = strlen(token) == 12 && strspn(token, letters) == 12;
  for (unsigned i = 0; i < PAGE_TILES && picker.start + i < u.export_pages;
       i++) {
    if (valid && c.image_surface_create_from_png) {
      char path[100];
      snprintf(path, sizeof path, PREVIEW_ROOT "/preview-%s/%u.png", token, i);
      void *image = c.image_surface_create_from_png(path);
      if (image && c.image_surface_get_width(image) > 0 &&
          c.image_surface_get_height(image) > 0)
        picker.images[i] = image;
      else if (image)
        c.surface_destroy(image);
    }
    redraw(picker.tiles[i]);
  }
}
static void picker_controls(void) {
  char label[80];
  if (picker.draft.count)
    snprintf(label, sizeof label, T(selected_count), picker.draft.count);
  else
    strcpy(label, T(choose_pages));
  setlabel(picker.title, label);
  setlabel(picker.all,
           picker.draft.count == u.export_pages ? T(deselect) : T(select_all));
  sensitive(picker.ok, picker.draft.count > 0);
  redraw(picker.ok);
}
static void picker_turn(unsigned start) {
  clear_preview();
  picker.start = start;
  unsigned end = start + PAGE_TILES;
  if (end > u.export_pages)
    end = (unsigned)u.export_pages;
  char position[80];
  if (start + 1 == end)
    snprintf(position, sizeof position, T(page_position), end, u.export_pages);
  else
    snprintf(position, sizeof position, T(page_span), start + 1, end,
             u.export_pages);
  setlabel(picker.position, position);
  picker.loading = command("preview_pages", ",\"first\":%u,\"serial\":%llu",
                           start + 1, ++picker.serial);
  for (unsigned i = 0; i < PAGE_TILES; i++) {
    char label[48] = "";
    if (start + i < end)
      snprintf(label, sizeof label, T(page), start + i + 1);
    setlabel(picker.tiles[i], label);
    sensitive(picker.tiles[i], start + i < end);
    redraw(picker.tiles[i]);
  }
}
static void picker_action(int a) {
  if (!u.export_pending || active_transfer() || *u.ticket || u.export_book ||
      !u.export_pages || u.export_pages > PAGE_LIMIT)
    return;
  if (a == OPEN_PAGES && u.page == SESSION) {
    picker.draft = picker.saved;
    picker.multi = picker.draft.count > 1;
    unsigned first = first_marked(&picker.draft);
    go(PAGE_PICKER);
    picker_controls();
    picker_turn(first ? (first - 1) / PAGE_TILES * PAGE_TILES : 0);
    return;
  }
  if (u.page != PAGE_PICKER)
    return;
  if (a == PREVIOUS && picker.start)
    picker_turn(picker.start - PAGE_TILES);
  else if (a == NEXT && picker.start + PAGE_TILES < u.export_pages)
    picker_turn(picker.start + PAGE_TILES);
  else if (a == PAGE_BACK || (a == PAGE_OK && picker.draft.count)) {
    if (a == PAGE_OK) {
      picker.saved = picker.draft;
      page_caption();
    }
    go(SESSION);
  } else if (a == PAGE_MODE) {
    // Switching modes only changes how the next tap is interpreted.
    picker.multi = !picker.multi;
    redraw(picker.mode);
  } else if (a == PAGE_ALL) {
    bool all = picker.draft.count == u.export_pages;
    picker.draft = (struct page_set){0};
    if (!all) {
      for (unsigned i = 0; i < u.export_pages; i++)
        toggle_page(&picker.draft, i);
      picker.multi = true;
      redraw(picker.mode);
    }
    picker_controls();
    for (int i = 0; i < PAGE_TILES; i++)
      redraw(picker.tiles[i]);
  } else if (a >= PAGE_TILE && a < PAGE_TILE + PAGE_TILES) {
    unsigned i = picker.start + a - PAGE_TILE;
    if (i >= u.export_pages)
      return;
    if (!picker.multi && picker.draft.count && !marked(&picker.draft, i)) {
      for (unsigned j = 0; j < PAGE_TILES && picker.start + j < u.export_pages;
           j++)
        if (marked(&picker.draft, picker.start + j))
          redraw(picker.tiles[j]);
      picker.draft = (struct page_set){0};
    }
    toggle_page(&picker.draft, i);
    picker_controls();
    redraw(picker.tiles[a - PAGE_TILE]);
  }
}

static gboolean paint_tile(W *widget, void *event, void *data) {
  (void)event;
  unsigned slot = (unsigned)(intptr_t)data, index = picker.start + slot;
  GtkAllocation area;
  g.gtk_widget_get_allocation(widget, &area);
  cairo_t *cr = g.gdk_cairo_create(g.gtk_widget_get_window(widget));
  if (!cr)
    return 0;
  if (!c.has_window(widget))
    c.translate(cr, area.x, area.y);
  c.set_source_rgb(cr, 1, 1, 1);
  path_box(cr, 0, 0, area.width, area.height);
  c.fill(cr);
  if (index < u.export_pages && area.width > 80 && area.height > 160) {
    bool selected = marked(&picker.draft, index);
    double h = area.height - 110, w = h * 0.75;
    if (w > area.width - 72) {
      w = area.width - 72;
      h = w / 0.75;
    }
    double x = (area.width - w) / 2, y = (area.height - h - 64) / 2;
    void *image = picker.images[slot];
    if (image) {
      double iw = c.image_surface_get_width(image),
             ih = c.image_surface_get_height(image);
      double scale = w / iw < h / ih ? w / iw : h / ih;
      c.save(cr);
      c.translate(cr, x + (w - iw * scale) / 2, y + (h - ih * scale) / 2);
      c.scale(cr, scale, scale);
      c.set_source_surface(cr, image, 0, 0);
      path_box(cr, 0, 0, iw, ih);
      c.fill(cr);
      c.restore(cr);
    } else {
      c.set_source_rgb(cr, 0.45, 0.45, 0.45);
      text_at(cr, widget, picker.loading ? T(loading) : T(no_preview), x + w / 2,
              y + h / 2, (int)w - 12, 1);
    }
    double edge = selected ? 0 : 0.58;
    c.set_source_rgb(cr, edge, edge, edge);
    c.set_line_width(cr, selected ? 8 : 2);
    c.rectangle(cr, x, y, w, h);
    c.stroke(cr);
    double cy = y + h + 43;
    c.set_source_rgb(cr, 0, 0, 0);
    text_at(cr, widget, g.gtk_button_get_label((GtkButton *)widget), x, cy,
            (int)w - 55, 0);
    if (selected)
      page_check(cr, x + w - 21, cy, true);
  }
  c.destroy(cr);
  return 1;
}

static void picker_screen(W *root) {
  W *v = picker.view = g.gtk_vbox_new(0, 4);
  pack(root, v, 1);
  W *top = grid(v, 1, 8, 0);
  button(top, 0, 0, TXT_back, PAGE_BACK);
  picker.mode = button(top, 0, 1, TXT_select, PAGE_MODE);
  picker.all = button(top, 0, 2, TXT_select_all, PAGE_ALL);
  picker.title = bind_text(g.gtk_label_new(T(choose_pages)), TXT_choose_pages);
  g.gtk_widget_set_name(picker.title, "section-title");
  g.gtk_table_attach_defaults((GtkTable *)top, picker.title, 3, 5, 0, 1);
  picker.ok = button(top, 0, 7, TXT_ok, PAGE_OK);
  rule(v);
  W *tiles = grid(v, 3, 3, 1);
  for (int i = 0; i < PAGE_TILES; i++) {
    picker.tiles[i] = button(tiles, i / 3, i % 3, TXT_empty, PAGE_TILE + i);
    g.gtk_widget_set_name(picker.tiles[i], "mercury-status");
  }
  picker.position = label(v, TXT_empty, 0);
  g.gtk_widget_set_name(picker.position, "mercury-status");
}
