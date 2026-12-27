/* The same GtkButton owns focus, hit testing and the accessible name.
 * Cairo supplies monochrome strokes where the default desktop theme would
 * paint a bevel. Pango uses the installed Ember and CJK fonts. */
#pragma once

static void path_box(cairo_t *cr, double x, double y, double w, double h) {
  c.move_to(cr, x, y);
  c.line_to(cr, x + w, y);
  c.line_to(cr, x + w, y + h);
  c.line_to(cr, x, y + h);
  c.line_to(cr, x, y);
}
static void text_at(cairo_t *cr, W *widget, const char *text, double x,
                    double y, int bound, int align) {
  if (!text || !*text || bound <= 0)
    return;
  void *layout = c.layout(widget, text);
  if (!layout)
    return;
  int w, h;
  c.measure(layout, &w, &h);
  if (w > bound) {
    c.set_width(layout, bound * 1024);
    c.ellipsize(layout, 2); // PANGO_ELLIPSIZE_MIDDLE keeps document extensions.
    c.measure(layout, &w, &h);
  }
  c.move_to(cr, align == 0 ? x : align < 0 ? x - w : x - w / 2, y - h / 2);
  c.show_layout(cr, layout);
  c.unref(layout);
}
static void list_icon(cairo_t *cr, int action, double x, double y) {
  c.translate(cr, x, y);
  c.scale(cr, 0.70, 0.70);
  c.set_line_width(cr, 4);
  if (action == ADD_PEER) {
    c.move_to(cr, -26, 0);
    c.line_to(cr, 26, 0);
    c.move_to(cr, 0, -26);
    c.line_to(cr, 0, 26);
    c.stroke(cr);
  } else if (action == TAB_ROW + TRANSFERS) {
    for (int side = -1; side <= 1; side += 2) {
      c.move_to(cr, -31 * side, -14 * side);
      c.line_to(cr, 31 * side, -14 * side);
      c.line_to(cr, 15 * side, -30 * side);
    }
    c.stroke(cr);
  } else if (action == TAB_ROW + PAIRED || action == DISCONNECT) {
    path_box(cr, -30, -29, 40, 54);
    c.move_to(cr, 19, -12);
    c.line_to(cr, 31, -12);
    c.line_to(cr, 31, 29);
    c.line_to(cr, 15, 29);
    c.move_to(cr, -16, 17);
    c.line_to(cr, -5, 17);
    c.stroke(cr);
  } else if (action == TAB_ROW + RECEIVED) {
    c.move_to(cr, 0, -32);
    c.line_to(cr, 0, 8);
    c.move_to(cr, -17, -9);
    c.line_to(cr, 0, 8);
    c.line_to(cr, 17, -9);
    c.move_to(cr, -30, 2);
    c.line_to(cr, -30, 25);
    c.line_to(cr, 30, 25);
    c.line_to(cr, 30, 2);
    c.stroke(cr);
  } else if (action == TAB_ROW + LOG) {
    c.arc(cr, 0, 0, 29, 3.8, 9.45);
    c.stroke(cr);
    c.move_to(cr, -32, -21);
    c.line_to(cr, -32, -1);
    c.line_to(cr, -12, -1);
    c.move_to(cr, 0, -18);
    c.line_to(cr, 0, 0);
    c.line_to(cr, 13, 9);
    c.stroke(cr);
  } else if (action == TAB_ROW + PREFERENCES) {
    for (int i = -1; i <= 1; ++i) {
      int x = i ? -10 : 12, y = i * 22;
      c.move_to(cr, -30, y);
      c.line_to(cr, x - 7, y);
      c.move_to(cr, x + 7, y);
      c.line_to(cr, 30, y);
      c.stroke(cr);
      c.arc(cr, x, y, 7, 0, 6.284);
      c.stroke(cr);
    }
  } else if (action == PICK || action == DRAFT) {
    c.move_to(cr, -32, -22);
    c.line_to(cr, -5, -22);
    c.line_to(cr, 2, -14);
    c.line_to(cr, 32, -14);
    c.line_to(cr, 32, 22);
    c.line_to(cr, -32, 22);
    c.line_to(cr, -32, -22);
    c.move_to(cr, -32, -5);
    c.line_to(cr, 32, -5);
    c.stroke(cr);
  } else {
    path_box(cr, -29, -24, 58, 41);
    c.move_to(cr, -37, 26);
    c.line_to(cr, 37, 26);
    c.stroke(cr);
  }
  c.scale(cr, 1 / 0.70, 1 / 0.70);
  c.translate(cr, -x, -y);
}
// Each icon shares its button and hit area with the caption. Keep all three
// positions fixed even as the selected device changes its online status.
static void peer_action(cairo_t *cr, W *widget, int action, int width,
                        int height, bool dim, const char *caption) {
  double mid = height / 2.0;
  c.set_source_rgb(cr, 0.68, 0.68, 0.68);
  c.set_line_width(cr, 2);
  c.move_to(cr, 0, height - 1);
  c.line_to(cr, width, height - 1);
  if (action != CONNECT_PAIRED) {
    c.move_to(cr, 1, mid - 30);
    c.line_to(cr, 1, mid + 30);
  }
  c.stroke(cr);
  double ink = dim ? 0.58 : 0.04;
  c.set_source_rgb(cr, ink, ink, ink);
  if (action == AUTO_RECEIVE)
    caption = T(auto);
  void *layout = c.layout(widget, caption);
  int label_width = 0, label_height = 0;
  if (layout) {
    c.measure(layout, &label_width, &label_height);
    c.unref(layout);
  }
  int max_label = width - 100;
  if (label_width > max_label)
    label_width = max_label;
  double left = (width - label_width - 68) / 2.0;
  double x = left + 23;
  c.set_line_width(cr, 4);
  if (action == CONNECT_PAIRED) {
    c.move_to(cr, x - 5, mid + 13);
    c.line_to(cr, x - 13, mid + 13);
    c.arc(cr, x - 13, mid, 13, 1.571, 4.712);
    c.line_to(cr, x - 5, mid - 13);
    c.move_to(cr, x + 5, mid - 13);
    c.line_to(cr, x + 13, mid - 13);
    c.arc(cr, x + 13, mid, 13, -1.571, 1.571);
    c.line_to(cr, x + 5, mid + 13);
    c.move_to(cr, x - 13, mid);
    c.line_to(cr, x + 13, mid);
    c.stroke(cr);
  } else if (action == AUTO_RECEIVE) {
    path_box(cr, x - 20, mid - 20, 40, 40);
    if (u.auto_checked) {
      c.fill(cr);
      c.set_source_rgb(cr, 1, 1, 1);
      c.move_to(cr, x - 13, mid);
      c.line_to(cr, x - 4, mid + 9);
      c.line_to(cr, x + 13, mid - 10);
      c.stroke(cr);
      c.set_source_rgb(cr, ink, ink, ink);
    } else {
      c.stroke(cr);
    }
  } else {
    c.move_to(cr, x + 8, mid - 4);
    c.line_to(cr, x + 8, mid - 23);
    c.line_to(cr, x - 23, mid - 23);
    c.line_to(cr, x - 23, mid + 23);
    c.line_to(cr, x - 1, mid + 23);
    c.move_to(cr, x - 13, mid + 14);
    c.line_to(cr, x - 5, mid + 14);
    c.move_to(cr, x + 3, mid + 3);
    c.line_to(cr, x + 24, mid + 24);
    c.move_to(cr, x + 24, mid + 3);
    c.line_to(cr, x + 3, mid + 24);
    c.stroke(cr);
  }
  text_at(cr, widget, caption, left + 68, mid, max_label, 0);
}
static void page_check(cairo_t *cr, double x, double y, bool checked) {
  c.set_line_width(cr, 4);
  c.rectangle(cr, x - 20, y - 20, 40, 40);
  if (checked) {
    c.fill(cr);
    c.set_source_rgb(cr, 1, 1, 1);
    c.move_to(cr, x - 13, y);
    c.line_to(cr, x - 4, y + 9);
    c.line_to(cr, x + 13, y - 10);
  }
  c.stroke(cr);
}
static gboolean paint_control(W *widget, void *event, void *data) {
  (void)event;
  int a = (int)(intptr_t)data;
  GtkAllocation rect;
  g.gtk_widget_get_allocation(widget, &rect);
  cairo_t *cr = g.gdk_cairo_create(g.gtk_widget_get_window(widget));
  if (!cr)
    return 0;
  if (!c.has_window(widget))
    c.translate(cr, rect.x, rect.y);
  double width = rect.width, height = rect.height, mid = height / 2;
  const char *caption = g.gtk_button_get_label((GtkButton *)widget);
  bool pressed = c.state(widget) == 1;
  bool dim = c.state(widget) == 4;
  bool local_action = widget == u.primary || a == EXPORT_SUMMARY ||
                      a == EXPORT_ALLOW || a == EXPORT_REJECT || a == ACCEPT ||
                      a == REJECT || a == CANCEL || a == CLOSE_SHARE;
  bool tab = a >= TAB_ROW && a < TAB_ROW + SECTIONS;
  bool active = tab && (int)u.tab == a - TAB_ROW;
  bool paired = a >= PEER_ROW && a < PEER_ROW + ROWS;
  bool expanded =
      paired && *u.peer && !strcmp(u.peer, u.peers[a - PEER_ROW].peer);
  bool service = a >= SERVICE_ROW && a < SERVICE_ROW + SERVICES;
  double bg = pressed && !local_action ? 0.83 : active || expanded ? 0.91 : 1;
  c.set_source_rgb(cr, bg, bg, bg);
  path_box(cr, 0, 0, width, height);
  c.fill(cr);
  if (a == PAGE_BACK || a == PAGE_MODE || a == PAGE_ALL || a == PAGE_OK) {
    double ink = dim ? 0.58 : 0.0;
    c.set_source_rgb(cr, ink, ink, ink);
    if (a == PAGE_BACK) {
      c.set_line_width(cr, 4);
      c.move_to(cr, 39, mid - 17);
      c.line_to(cr, 22, mid);
      c.line_to(cr, 39, mid + 17);
      c.stroke(cr);
      text_at(cr, widget, caption, 60, mid, width - 68, 0);
    } else if (a == PAGE_MODE) {
      text_at(cr, widget, caption, 78, mid, width - 86, 0);
      page_check(cr, 36, mid, picker.multi);
    } else if (a == PAGE_ALL) {
      text_at(cr, widget, caption, 18, mid, width - 28, 0);
    } else {
      text_at(cr, widget, caption, width - 28, mid, width - 40, -1);
    }
  } else if (tab) {
    double tint = dim && !active ? 0.48 : 0;
    c.set_source_rgb(cr, tint, tint, tint);
    if (active) {
      path_box(cr, 0, 0, 7, height);
      c.fill(cr);
    }
    list_icon(cr, a, 50, mid);
    text_at(cr, widget, caption, 94, mid, width - 104, 0);
  } else if (a == CONNECT_PAIRED || a == AUTO_RECEIVE || a == FORGET) {
    peer_action(cr, widget, a, (int)width, (int)height, dim, caption);
  } else if (a == NAV_BACK || a == EXIT) {
    double x = width / 2;
    c.set_source_rgb(cr, 0, 0, 0);
    c.set_line_width(cr, 4);
    if (a == EXIT) {
      c.move_to(cr, x - 14, mid - 14);
      c.line_to(cr, x + 14, mid + 14);
      c.move_to(cr, x + 14, mid - 14);
      c.line_to(cr, x - 14, mid + 14);
    } else {
      c.move_to(cr, x + 8, mid - 17);
      c.line_to(cr, x - 9, mid);
      c.line_to(cr, x + 8, mid + 17);
    }
    c.stroke(cr);
  } else if (local_action) {
    bool black = a == EXPORT_ALLOW || a == ACCEPT || widget == u.primary;
    double left = 8, top = 10, r = 9, right = width - left,
           bottom = height - top;
    c.set_line_width(cr, 3);
    c.move_to(cr, left + r, top);
    c.line_to(cr, right - r, top);
    c.curve_to(cr, right - 4, top, right, top + 4, right, top + r);
    c.line_to(cr, right, bottom - r);
    c.curve_to(cr, right, bottom - 4, right - 4, bottom, right - r, bottom);
    c.line_to(cr, left + r, bottom);
    c.curve_to(cr, left + 4, bottom, left, bottom - 4, left, bottom - r);
    c.line_to(cr, left, top + r);
    c.curve_to(cr, left, top + 4, left + 4, top, left + r, top);
    c.set_source_rgb(cr, 0, 0, 0);
    if (black != pressed) {
      c.fill(cr);
      c.set_source_rgb(cr, 1, 1, 1);
    } else
      c.stroke(cr);
    text_at(cr, widget, caption, width / 2, mid, width - 32, 1);
  } else {
    c.set_source_rgb(cr, 0.68, 0.68, 0.68);
    c.set_line_width(cr, 2);
    c.move_to(cr, 0, height - 1);
    c.line_to(cr, width, height - 1);
    c.stroke(cr);
    double ink = dim ? 0.5 : 0.04;
    c.set_source_rgb(cr, ink, ink, ink);
    bool option = false, check = false;
    if (service || a == OVERLAY) {
      option = true;
      check = service ? u.enabled[a - SERVICE_ROW] : u.overlay_enabled;
      if (!service)
        caption = T(overlay);
      c.set_line_width(cr, 4);
      path_box(cr, width - 58, mid - 20, 42, 40);
      c.stroke(cr);
    }
    bool nearby = a >= NEAR_ROW && a < NEAR_ROW + NEAR;
    bool icon = a == ADD_PEER || a == PICK || a == DRAFT || a == SEND_NOW ||
                a == DISCONNECT;
    int x = icon                                     ? 82
            : a == CHANGE_TARGET || a == OPEN_PAGES  ? 0
            : service || a == OVERLAY || a == RENAME ? 24
                                                     : 10;
    if (icon)
      list_icon(cr, a, 34, mid);
    const char *value = NULL;
    if (a == DISCONNECT || a == CHANGE_TARGET || a == SEND_NOW)
      value = u.connected_name;
    if (a == OPEN_PAGES)
      value = picker.range;
    if (nearby) {
      unsigned pos = u.near_page * NEAR + a - NEAR_ROW;
      if (pos >= u.visible_n) {
        c.destroy(cr);
        return 1;
      }
      struct row *r = &u.nearby[u.visible_near[pos]];
      value = r->forget_pending ? T(unpairing)
              : !r->enabled  ? T(unavailable)
              : r->incoming && !r->automatic ? T(pair_request)
              : r->incoming  ? T(request_connect)
              : r->automatic ? T(online)
                             : T(pair);
    }
    char peer_state[80];
    if (paired) {
      struct row *r = &u.peers[a - PEER_ROW];
      snprintf(peer_state, sizeof peer_state, "%s    ·    %s",
               r->automatic ? T(auto) : T(ask_first), presence(r->peer));
      value = r->forget_pending ? T(unpairing) : peer_state;
    }
    struct row *record = NULL;
    if (a >= HISTORY_ROW && a < HISTORY_ROW + HISTORY_ROWS)
      record = &u.history_data[a - HISTORY_ROW];
    if (a >= RECENT_ROW && a < RECENT_ROW + RECENT)
      record = &u.recent[a - RECENT_ROW];
    if (record) {
      if (a >= HISTORY_ROW && u.receipt && record->id == u.receipt) {
        path_box(cr, 0, 10, 7, height - 20);
        c.fill(cr);
        c.set_line_width(cr, 4);
        c.move_to(cr, 16, mid);
        c.line_to(cr, 27, mid + 12);
        c.line_to(cr, 50, mid - 14);
        c.stroke(cr);
      } else {
        int direction = record->incoming ? 1 : -1;
        c.set_line_width(cr, 3);
        c.move_to(cr, 26, mid - 18 * direction);
        c.line_to(cr, 26, mid + 18 * direction);
        c.move_to(cr, 13, mid + 4 * direction);
        c.line_to(cr, 26, mid + 18 * direction);
        c.line_to(cr, 39, mid + 4 * direction);
        c.stroke(cr);
      }
      x = 65;
      int reserve = a >= HISTORY_ROW && u.inbox ? 260 : 182;
      text_at(cr, widget, caption, x, mid - 25, width - x - reserve, 0);
      text_at(cr, widget, record->outcome, width - 16, mid - 25, reserve - 22,
              -1);
      c.set_source_rgb(cr, 0.27, 0.27, 0.27);
      text_at(cr, widget, record->info, x, mid + 25, width - x - 16, 0);
      c.destroy(cr);
      return 1;
    }
    bool file = a >= BOOK_ROW && a < BOOK_ROW + ROWS;
    if (file && u.outbox)
      value = T(remove);
    bool selected = file && !u.outbox && u.books[a - BOOK_ROW].selected;
    bool folder = file && u.books[a - BOOK_ROW].dir;
    int reserve = paired ? 490
                  : a == OPEN_PAGES ? (int)(width * 0.60)
                  : (a == DISCONNECT || a == CHANGE_TARGET || a == SEND_NOW)
                      ? (int)(width * 0.43)
                      : (value && *value ? 186 : 0);
    if (service) {
      int i = a - SERVICE_ROW;
      const char *state = !u.services_ready ? T(updating)
                          : i == EXPORT     ? (u.running[i]   ? T(exporting)
                                               : u.enabled[i] ? T(enabled)
                                                              : T(disabled))
                          : u.running[i]    ? T(scanning)
                                            : T(paused);
      text_at(cr, widget, caption, x, mid - 24, width - x - 70, 0);
      c.set_source_rgb(cr, 0.30, 0.30, 0.30);
      text_at(cr, widget, state, x, mid + 24, width - x - 70, 0);
    } else
      text_at(cr, widget, caption, x, mid, width - x - 78 - reserve, 0);
    if (value) {
      c.set_source_rgb(cr, 0.27, 0.27, 0.27);
      text_at(cr, widget, value, width - 71, mid, reserve, -1);
    }
    c.set_source_rgb(cr, ink, ink, ink);
    c.set_line_width(cr, 4);
    if (check || selected) {
      c.move_to(cr, width - 54, mid);
      c.line_to(cr, width - 43, mid + 11);
      c.line_to(cr, width - 20, mid - 13);
      c.stroke(cr);
    } else if (expanded) {
      c.move_to(cr, width - 52, mid + 7);
      c.line_to(cr, width - 38, mid - 7);
      c.line_to(cr, width - 24, mid + 7);
      c.stroke(cr);
    } else if (!option && (!file || folder)) {
      c.move_to(cr, width - 43, mid - 14);
      c.line_to(cr, width - 29, mid);
      c.line_to(cr, width - 43, mid + 14);
      c.stroke(cr);
    }
  }
  c.destroy(cr);
  return 1;
}

// The stock desktop theme renders an almost white trough on this panel.
// Leave progress semantics in GTK and draw a single, unambiguous ink level.
static gboolean progress_draw(W *widget, void *event, void *data) {
  (void)event;
  (void)data;
  GtkAllocation r;
  g.gtk_widget_get_allocation(widget, &r);
  cairo_t *cr = g.gdk_cairo_create(g.gtk_widget_get_window(widget));
  if (!cr)
    return 0;
  if (!c.has_window(widget))
    c.translate(cr, r.x, r.y);
  double mid = r.height / 2.0;
  int w = r.width - 130;
  c.set_source_rgb(cr, 1, 1, 1);
  path_box(cr, 0, 0, r.width, r.height);
  c.fill(cr);
  c.set_source_rgb(cr, 0.73, 0.73, 0.73);
  path_box(cr, 0, mid - 6, w, 12);
  c.fill(cr);
  c.set_source_rgb(cr, 0, 0, 0);
  path_box(cr, 0, mid - 6, w * u.percent / 100.0, 12);
  c.fill(cr);
  char label[20];
  snprintf(label, sizeof label, "%u%%", u.percent);
  text_at(cr, widget, label, r.width - 4, mid, 124, -1);
  c.destroy(cr);
  return 1;
}

// Only the service snapshot and discovery/session transitions repaint this
// area.
static gboolean rail_draw(W *widget, void *event, void *data) {
  (void)event;
  (void)data;
  GtkAllocation rect;
  g.gtk_widget_get_allocation(widget, &rect);
  cairo_t *cr = g.gdk_cairo_create(g.gtk_widget_get_window(widget));
  if (!cr)
    return 0;
  const int w = rect.width - 48;
  c.set_source_rgb(cr, 1, 1, 1);
  path_box(cr, 0, 0, rect.width, rect.height);
  c.fill(cr);
  c.set_source_rgb(cr, 0.1, 0.1, 0.1);
  c.set_line_width(cr, 4);
  c.arc(cr, 34, 42, 8, 0, 6.284);
  if (u.connected || u.online_count)
    c.fill(cr);
  else
    c.stroke(cr);
  char count[40];
  snprintf(count, sizeof count, T(online_count), u.online_count);
  const char *state = u.connected                  ? T(connected)
                      : u.connecting               ? T(linking)
                      : u.online_count             ? count
                      : u.scanning && u.scan_begin ? T(looking)
                                                   : T(standby);
  text_at(cr, widget, state, 62, 42, w - 39, 0);
  if (u.capacity && u.free_bytes <= u.capacity) {
    char free_space[64];
    if (u.free_bytes >= 1073741824ULL)
      snprintf(free_space, sizeof free_space, T(free_gib),
               u.free_bytes / 1073741824.0);
    else
      snprintf(free_space, sizeof free_space, T(free_mib),
               u.free_bytes / 1048576ULL);
    c.set_source_rgb(cr, 0.73, 0.73, 0.73);
    path_box(cr, 24, 109, w, 9);
    c.fill(cr);
    c.set_source_rgb(cr, 0.10, 0.10, 0.10);
    path_box(cr, 24, 109, w * (1.0 - (double)u.free_bytes / u.capacity), 9);
    c.fill(cr);
    text_at(cr, widget, free_space, 24, 167, w, 0);
  }
  if (*u.version) {
    c.set_source_rgb(cr, 0.25, 0.25, 0.25);
    text_at(cr, widget, u.version, 24, 232, w, 0);
  }
  c.destroy(cr);
  return 1;
}

static gboolean rule_draw(W *widget, void *event, void *data) {
  (void)data;
  (void)event;
  GtkAllocation a;
  g.gtk_widget_get_allocation(widget, &a);
  cairo_t *cr = g.gdk_cairo_create(g.gtk_widget_get_window(widget));
  if (!cr)
    return 0;
  c.set_source_rgb(cr, 0.24, 0.24, 0.24);
  path_box(cr, 0, 0, a.width, a.height);
  c.fill(cr);
  c.destroy(cr);
  return 1;
}
static void rule(W *box) {
  W *bar = g.gtk_drawing_area_new();
  g.set(bar, "height-request", 3, NULL);
  g.g_signal_connect_data(bar, "expose-event", (GCallback)rule_draw, NULL, NULL,
                          0);
  pack(box, bar, 0);
}

static W *panel(W *page, W **heading, const char *text) {
  W *body = g.gtk_vbox_new(0, 14);
  pack(page, body, 0);
  *heading = g.gtk_label_new(text);
  g.set(*heading, "xalign", 0.0f, "ellipsize", 3, NULL);
  g.gtk_widget_set_name(*heading, "dialog-title");
  pack(body, *heading, 0);
  rule(body);
  return body;
}
