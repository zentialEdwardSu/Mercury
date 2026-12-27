#pragma once

static const char *const locale_names[] = {"system", "en", "zh-CN"};
static const enum text_id language_labels[] = {TXT_system, TXT_english, TXT_chinese};

// Fixed captions are set when a widget is created and refreshed in place.
// Never translate a user-provided file name, alias or an existing GTK label.
static struct {
  W *widget;
  enum text_id id;
} captions[128];
static size_t caption_count;

static W *bind_text(W *w, enum text_id id) {
  if (id != TXT_empty) {
    if (caption_count == sizeof captions / sizeof captions[0])
      abort();
    captions[caption_count].widget = w;
    captions[caption_count++].id = id;
  }
  return w;
}

// Explicit newlines avoid GTK 2's height estimates for wrapped labels on
// the Scribe. Break long links at a code point boundary, not in mid-UTF-8.
static const char *notes_line(const char *s) {
  const char *p = s, *space = NULL;
  unsigned cells = 0;
  while (*p && *p != '\n') {
    unsigned width = (unsigned char)*p < 128 ? 1 : 2;
    if (cells + width > 36)
      return space ? space : p;
    cells += width;
    if (*p == ' ')
      space = p + 1;
    do {
      ++p;
    } while (((unsigned char)*p & 0xc0) == 0x80);
  }
  return p + (*p == '\n');
}

static unsigned notes_text(char *page, size_t capacity) {
  unsigned pages = 0;
  const char *s = u.notes;
  do {
    size_t used = (size_t)snprintf(page, capacity, "%s\n\n", T(notes));
    for (int i = 0; *s && i < 14; ++i) {
      const char *end = notes_line(s);
      size_t length = (size_t)(end - s);
      if (length && end[-1] == '\n')
        --length;
      if (used + length + 2 >= capacity)
        break;
      memcpy(page + used, s, length);
      used += length;
      page[used++] = '\n';
      page[used] = 0;
      s = end;
    }
    if (++pages > u.note_index)
      break;
  } while (*s);
  u.note_index = pages - 1;
  for (unsigned lines = 0; *s; ++lines) {
    if (lines % 14 == 0)
      ++pages;
    s = notes_line(s);
  }
  return pages;
}

static void update_controls(void) {
  char label[200];
  for (unsigned i = 0; i < 3; ++i) {
    snprintf(label, sizeof label, "%s%s", translated(language_labels[i]),
             u.language_id == i ? " ✓" : "");
    setlabel(u.language[i], label);
    sensitive(u.language[i], !u.installing);
  }
  show(u.update_button, OFFICIAL_BUILD);
  if (!OFFICIAL_BUILD)
    u.update_message = TXT_dev_updates;
  if (u.update_message == TXT_available)
    snprintf(label, sizeof label, T(available), u.update_version);
  else
    snprintf(label, sizeof label, "%s", translated(u.update_message));
  setlabel(u.update_state, label);
  sensitive(u.update_button, !u.checking_update && !u.installing);
  bool available = OFFICIAL_BUILD && *u.update_version && *u.notes;
  show(u.update_notes, available);
  show(u.restart_hint, available);
  show(u.install, available);
  sensitive(u.install, available && !u.installing);
  char page[1600];
  unsigned pages = available ? notes_text(page, sizeof page) : 0;
  if (available)
    setlabel(u.update_notes, page);
  show(u.notes_page, pages > 1);
  show(u.notes_prev, pages > 1);
  show(u.notes_next, pages > 1);
  snprintf(label, sizeof label, "%u / %u", u.note_index + 1, pages);
  setlabel(u.notes_page, label);
  sensitive(u.notes_prev, u.note_index > 0);
  sensitive(u.notes_next, u.note_index + 1 < pages);
}

static void apply_language(const Packet *p) {
  chinese = !strcmp(STR(p, "locale"), "zh-CN");
  u.language_id = 0;
  for (unsigned i = 0; i < 3; ++i)
    if (!strcmp(STR(p, "language"), locale_names[i]))
      u.language_id = i;
  for (size_t i = 0; i < caption_count; ++i)
    setlabel(captions[i].widget, translated(captions[i].id));
  if (*u.alias)
    row_label(u.name_button, u.alias);
  setlabel(u.overlay_button, u.overlay_enabled ? T(overlay_on) : T(overlay));
  setlabel(u.near_primary, u.radio_blocked ? T(radio_busy)
          : u.scan_begin ? (u.ble_only ? T(bluetooth_scan) : T(scan))
          : u.ble_only ? T(no_bluetooth) : T(no_devices));
  status("%s", "");
  draft_controls();
  update_controls();
  navigation();
  redraw(u.sidebar);
}

static void update_event(const Packet *p) {
  u.checking_update = false;
  u.installing = false;
  u.note_index = 0;
  u.notes[0] = u.update_version[0] = 0;
  const char *state = STR(p, "state");
  const char *version = STR(p, "version");
  const char *notes = STR(p, "notes");
  u.update_message = TXT_update_failed;
  if (!strcmp(state, "available") && *version && *notes &&
      strlen(version) < sizeof u.update_version &&
      strspn(version, "0123456789.") == strlen(version) &&
      strlen(notes) < sizeof u.notes) {
    strcpy(u.update_version, version);
    strcpy(u.notes, notes);
    u.update_message = TXT_available;
  } else if (!strcmp(state, "current"))
    u.update_message = TXT_up_to_date;
  else if (!strcmp(state, "busy"))
    u.update_message = TXT_update_busy;
  else if (!strcmp(state, "source"))
    u.update_message = TXT_update_source;
  else if (!strcmp(state, "kpm"))
    u.update_message = TXT_update_kpm;
  else if (!strcmp(state, "invalid"))
    u.update_message = TXT_update_invalid;
  else if (!strcmp(state, "recovery")) {
    u.update_message = TXT_update_recovery;
    status("%s", T(update_recovery));
  }
  rail_controls();
  update_controls();
}
