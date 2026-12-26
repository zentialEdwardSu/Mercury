#define _GNU_SOURCE
#include "gtk_abi.h"
#include "packet.h"
#include <fcntl.h>
#include <math.h>
#include <signal.h>
#include <stdarg.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <time.h>

#define TITLE "L:A_N:application_ID:io.peerconnection.mercury_PC:T"
#define ROWS 16
#define NEAR 6
#define RECENT 6
#define HISTORY_ROWS 15
enum service { WIFI, BLUETOOTH, EXPORT, SERVICES };
static const char *const service_key[] = {"wifi", "bluetooth", "export"};
typedef GtkWidget W;
enum page {
  DISCOVER,
  PIN,
  SESSION,
  COMPOSE,
  FILES,
  PEERS,
  HISTORY,
  EXPORT_CONFIRM,
  PAGE_PICKER,
  PAGES
};
#define PAGE_TILES 9
#define PAGE_LIMIT 100000
struct page_set {
  unsigned count;
  unsigned char bits[PAGE_LIMIT / 4];
};
struct picker {
  W *main, *view, *open, *mode, *title, *ok, *all, *position;
  W *tiles[PAGE_TILES];
  void *images[PAGE_TILES];
  struct page_set saved, draft;
  unsigned start;
  Number serial;
  bool multi, loading;
  char range[100];
};
static struct picker picker;
static void page_caption(void);
static void picker_action(int action);
static void picker_preview(const Packet *p);
static void clear_preview(void);
static gboolean paint_tile(W *widget, void *event, void *data);
struct row {
  Number id;
  int used, enabled, dir, automatic, incoming, selected, forget_pending;
  char outcome[40], info[360];
  char label[520], peer[65], marker[24];
};
enum section { TRANSFERS, PAIRED, RECEIVED, LOG, SECTIONS };
enum file_stage {
  FILE_PREPARING,
  FILE_OPENING_PIPE,
  FILE_STREAMING,
  FILE_VERIFYING,
  FILE_AWAITING_RECEIPT
};
struct recent_list {
  W *rows[RECENT], *empty, *more;
};
struct ui {
  W *sidebar, *tabs[SECTIONS], *rail_state, *warn_wrap, *pin_entry,
      *peer_connect;
  W *forget_button, *add_peer, *refresh, *stop_connect;
  unsigned online_count, percent;
  W *overlay_button, *name_button, *service[SERVICES];
  long long confirm_disable_until, confirm_forget_until;
  bool enabled[SERVICES], running[SERVICES], services_ready;
  W *peer_actions[ROWS], *connect[ROWS], *automatic[ROWS], *forget_action[ROWS];
  bool overlay_enabled, overlay_ready;
  struct recent_list recent_view[2];
  struct row recent[RECENT];
  unsigned recent_n;
  bool scanning, ble_only, connecting, radio_blocked, display_pin, recent_ok;
  char connected_id[65];
  Number free_bytes, capacity;
  long long scan_begin;
  enum section tab;

  W *window, *pages, *status, *head, *code, *submit, *bar, *offer, *peer_label,
      *near_primary, *near_export, *entry, *counter;
  W *nav_back, *session_list, *session_dialog, *dialog_title;
  W *dismiss_share, *dialog_buttons, *warning_title, *warning_doc,
      *target_action;
  W *empty_peers, *empty_history, *empty_files;
  unsigned warn_page, warn_total;
  char warnings[8][224];
  Number receipt, prior_bytes;
  enum file_stage file_stage;
  bool inbox;
  W *history_title;
  char version[36];
  long long confirm_delete_until;
  W *history_delete, *history_clear, *switch_device;
  W *device[NEAR], *files[ROWS], *paired[ROWS], *accept, *reject, *send,
      *digits, *history_rows[HISTORY_ROWS], *primary, *summary, *auto_button,
      *export_warning, *cancel_transfer, *receive_controls, *export_title;
  struct row nearby[32], books[ROWS], peers[ROWS];
  unsigned near_page, book_page, peer_page, books_n, peers_n;
  bool auto_checked;
  bool file_active, more_books, more_peers, connected, editing, forget,
      closing, done, keyboard;
  enum page page;
  char pin[7], ticket[33], file_id[33], peer[65], alias[256], feedback[600];
  struct row history_data[HISTORY_ROWS];
  unsigned history_page, history_n;
  bool more_history, exporting, export_pending, export_book,
      clear_history_pending;
  char export_name[256], connected_name[256];
  Number export_pages;
  double touch_x, touch_y;
  long long touch_at;
  enum page touch_page;
  bool suppress_click, sidebar_touch, scan_pending, service_pending;
  W *page_number[PAGES];
  Number chosen, revision;
  Number file_operation, handoff_operation, export_operation;
  bool outbox, pairing;
  W *draft[2], *send_now, *up, *near_title;
  unsigned visible_near[32], visible_n;
  long long expiry, closing_at, last_redraw;
  pid_t lipc;
  long long lipc_at;
  bool keyboard_requested;
};
static struct gtk_api g;
struct cairo_api {
  void (*destroy)(cairo_t *);
  void (*set_source_rgb)(cairo_t *, double, double, double);
  void (*set_line_width)(cairo_t *, double);
  void (*rectangle)(cairo_t *, double, double, double, double);
  void (*move_to)(cairo_t *, double, double);
  void (*line_to)(cairo_t *, double, double);
  void (*curve_to)(cairo_t *, double, double, double, double, double, double);
  void (*stroke)(cairo_t *);
  void (*fill)(cairo_t *);
  void *(*layout)(W *, const char *);
  void (*measure)(void *, int *, int *);
  void (*show_layout)(cairo_t *, void *);
  void (*unref)(void *);
  int (*has_window)(W *);
  int (*state)(W *);
  W *(*hbox)(int, int);
  W *(*child)(W *);
  W *(*align)(float, float, float, float);
  void (*arc)(cairo_t *, double, double, double, double, double);
  void (*set_width)(void *, int);
  void (*ellipsize)(void *, int);
  int (*root_coords)(void *, double *, double *);
  void (*stop_emission)(void *, const char *);
  void (*scale)(cairo_t *, double, double);
  void (*translate)(cairo_t *, double, double);
  void *(*image_surface_create_from_png)(const char *);
  int (*image_surface_get_width)(void *);
  int (*image_surface_get_height)(void *);
  void (*surface_destroy)(void *);
  void (*set_source_surface)(cairo_t *, void *, double, double);
  void (*save)(cairo_t *);
  void (*restore)(cairo_t *);
  int (*screen_width)(void), (*screen_height)(void);
};
static struct cairo_api c;
static bool load_cairo(void) {
  void *library = load_library("libcairo.so.2");
  bool ok = true;
#define CAIRO(name) ok = load_symbol(library, "cairo_" #name, &c.name) && ok
  CAIRO(destroy);
  CAIRO(set_source_rgb);
  CAIRO(set_line_width);
  CAIRO(rectangle);
  CAIRO(move_to);
  CAIRO(line_to);
  CAIRO(curve_to);
  CAIRO(stroke);
  CAIRO(fill);
  void *gtk = load_library("libgtk-x11-2.0.so.0");
  ok = load_symbol(gtk, "gtk_widget_create_pango_layout", &c.layout) && ok;
  ok = load_symbol(gtk, "pango_layout_get_pixel_size", &c.measure) && ok;
  ok = load_symbol(gtk, "pango_cairo_show_layout", &c.show_layout) && ok;
  ok = load_symbol(gtk, "g_object_unref", &c.unref) && ok;
  ok = load_symbol(gtk, "gtk_widget_get_has_window", &c.has_window) && ok;
  ok = load_symbol(gtk, "gtk_widget_get_state", &c.state) && ok;
  ok = load_symbol(gtk, "gtk_hbox_new", &c.hbox) && ok;
  ok = load_symbol(gtk, "gtk_bin_get_child", &c.child) && ok;
  CAIRO(arc);
  ok = load_symbol(gtk, "gtk_alignment_new", &c.align) && ok;
  ok = load_symbol(gtk, "pango_layout_set_width", &c.set_width) && ok;
  ok = load_symbol(gtk, "pango_layout_set_ellipsize", &c.ellipsize) && ok;
  CAIRO(translate);
  CAIRO(scale);
  CAIRO(save);
  CAIRO(restore);
  CAIRO(set_source_surface);
  CAIRO(surface_destroy);
  CAIRO(image_surface_get_width);
  CAIRO(image_surface_get_height);
  // Builds of Cairo without PNG support still allow choosing by page number.
  load_symbol(library, "cairo_image_surface_create_from_png",
              &c.image_surface_create_from_png);
  ok = load_symbol(gtk, "gdk_event_get_root_coords", &c.root_coords) && ok;
  ok = load_symbol(gtk, "g_signal_stop_emission_by_name", &c.stop_emission) &&
       ok;
  ok = load_symbol(gtk, "gdk_screen_width", &c.screen_width) && ok;
  ok = load_symbol(gtk, "gdk_screen_height", &c.screen_height) && ok;
#undef CAIRO
  return ok;
}
static struct ui u;
static volatile sig_atomic_t ending, raising;
static long long now(void) {
  struct timespec t;
  clock_gettime(CLOCK_BOOTTIME, &t);
  return t.tv_sec * 1000LL + t.tv_nsec / 1000000;
}
static void signal_ui(int sig) {
  if (sig == SIGUSR1)
    raising = 1;
  else
    ending = 1;
}
static void setlabel(W *w, const char *text) {
  if (w)
    g.set(w, "label", text, NULL);
}
static void sensitive(W *w, bool active) {
  if (w)
    g.set(w, "sensitive", (int)active, NULL);
}
static void show(W *widget, bool visible);
static void status(const char *fmt, ...) {
  va_list args;
  va_start(args, fmt);
  vsnprintf(u.feedback, sizeof(u.feedback), fmt, args);
  va_end(args);
  setlabel(u.status, u.feedback);
  show(u.status, *u.feedback != 0);
}
static bool command(const char *op, const char *fmt, ...) {
  char extra[LIMIT + 1];
  va_list args;
  va_start(args, fmt);
  int n = vsnprintf(extra, sizeof(extra), fmt, args);
  va_end(args);
  bool ok = !u.closing && n >= 0 && n <= LIMIT && post(op, extra);
  clear_private(extra, sizeof(extra));
  if (!ok)
    status("操作未发送，请重试或退出");
  return ok;
}
static void keyboard(bool open) {
  u.keyboard_requested = open;
  if (!u.window || u.lipc > 0 || (!open && !u.keyboard))
    return;
  pid_t pid = fork();
  if (pid == 0) {
    // 5.20.3 takes owner:layout:flags for open and just the owner for close.
    const char *request = !open ? "io.peerconnection.mercury"
                          : u.page == PIN ? "io.peerconnection.mercury:pad:0"
                                          : "io.peerconnection.mercury:abc:1";
    execl("/usr/bin/lipc-set-prop", "lipc-set-prop", "-s", "com.lab126.keyboard",
          open ? "open" : "close", request, (char *)NULL);
    _exit(127);
  }
  if (pid > 0) {
    u.lipc = pid;
    u.lipc_at = now();
    u.keyboard = open;
  } else
    status("无法打开系统键盘，请轻点输入框重试");
}
static void keyboard_tick(void) {
  if (u.lipc <= 0)
    return;
  int status_code = 0;
  if (waitpid(u.lipc, &status_code, WNOHANG) == 0) {
    if (now() - u.lipc_at > 2000)
      kill(u.lipc, SIGKILL);
    return;
  }
  u.lipc = 0;
  if (u.keyboard_requested != u.keyboard)
    keyboard(u.keyboard_requested);
  else if (u.keyboard && status_code != 0)
    status("无法打开系统键盘，请轻点输入框重试");
}
static void open_keyboard(W *widget) {
  if (!widget)
    return;
  g.focus(widget);
  keyboard(true);
}
static gboolean reopen_keyboard(W *widget, void *event, void *data) {
  (void)event;
  (void)data;
  open_keyboard(widget);
  return 0;
}
static void pin_text(const char *digits) {
  clear_private(u.pin, sizeof u.pin);
  size_t n = strlen(digits);
  if (u.page == PIN && !u.display_pin && u.expiry > now() && n <= 6 &&
      strspn(digits, "0123456789") == n)
    memcpy(u.pin, digits, n);
  sensitive(u.submit, strlen(u.pin) == 6);
}
static void filter_digits(W *widget, const char *text, int length,
                          int *position, void *data) {
  (void)position;
  (void)data;
  if (length < 0)
    length = (int)strlen(text);
  for (int i = 0; i < length; i++)
    if (text[i] < '0' || text[i] > '9') {
      c.stop_emission(widget, "insert-text");
      return;
    }
}
static void pin_changed(W *widget, void *data) {
  (void)data;
  const char *s = g.text((GtkEntry *)widget);
  pin_text(s);
  if (*s && !*u.pin)
    g.gtk_entry_set_text((GtkEntry *)widget, "");
}
static void wipe(void) {
  if (u.digits && *g.text((GtkEntry *)u.digits))
    g.gtk_entry_set_text((GtkEntry *)u.digits, "");
  clear_private(u.pin, sizeof u.pin);
  u.display_pin = false;
  u.expiry = 0;
  sensitive(u.submit, false);
  setlabel(u.code, "");
}
static const char *const title[PAGES] = {"Mercury",  "配对设备", "Mercury",
                                         "本机名称", "选择文件", "已配对设备",
                                         "传输历史", "Mercury", "选择页面"};
static void redraw(W *w) {
  if (w)
    g.gtk_widget_queue_draw_area(w, 0, 0, 2480, 2480);
}
static bool active_transfer(void) { return u.file_active || u.exporting; }
static bool task_open(void) {
  return u.page == EXPORT_CONFIRM || u.page == PAGE_PICKER ||
         (u.page == SESSION &&
          (active_transfer() || *u.ticket || u.export_pending));
}
static bool busy(void) {
  return task_open() || u.connecting || u.page == PIN || active_transfer() ||
         *u.ticket;
}
static void rail_controls(void) {
  bool idle = !busy();
  for (int i = 0; i < SECTIONS; i++)
    sensitive(u.tabs[i], idle);
  sensitive(u.name_button, idle && u.page != COMPOSE);
  sensitive(u.overlay_button,
            idle && u.overlay_ready && u.services_ready && u.enabled[EXPORT]);
  for (int i = 0; i < SERVICES; i++)
    sensitive(u.service[i], u.services_ready);
}
static void navigation(void) {
  show(picker.main, u.page != PAGE_PICKER);
  show(picker.view, u.page == PAGE_PICKER);
  bool root = u.page == DISCOVER || u.page == SESSION || u.page == PEERS ||
              u.page == HISTORY;

  enum section section = u.page == PEERS     ? PAIRED
                         : u.page == HISTORY ? (u.inbox ? RECEIVED : LOG)
                                             : TRANSFERS;
  if (u.tab != section) {
    W *previous = u.tabs[u.tab];
    u.tab = section;
    redraw(previous);
    redraw(u.tabs[u.tab]);
  }
  show(u.warn_wrap, u.page == EXPORT_CONFIRM);
  show(u.session_dialog, u.page == SESSION && task_open());
  if (u.page != DISCOVER)
    u.pairing = false;
  sensitive(u.recent_view[1].more, !busy());
  sensitive(u.recent_view[0].more, !busy());
  rail_controls();
  show(u.nav_back, !root && u.page != EXPORT_CONFIRM);
  setlabel(u.head, u.page == FILES && u.outbox ? "待发文件"
                   : root                      ? "Mercury"
                                               : title[u.page]);
}
static struct row *online_row(const char *peer) {
  if (!u.scanning || !*peer)
    return NULL;
  for (unsigned i = 0; i < 32; i++) {
    struct row *r = &u.nearby[i];
    if (r->used && r->enabled && r->automatic && !strcmp(peer, r->peer))
      return r;
  }
  return NULL;
}
static const char *presence(const char *peer) {
  if (u.connected && !strcmp(peer, u.connected_id))
    return "已连接";
  struct row *online = online_row(peer);
  if (online)
    return u.ble_only ? "可直连" : online->incoming ? "请求连接" : "在线";
  return !u.scanning ? "未查找" : u.scan_begin ? "查找中" : "未发现";
}
// Each paired identity is counted once, including while discovery hints merge.
static unsigned count_online(void) {
  unsigned n = 0;
  for (unsigned i = 0; i < 32; i++) {
    struct row *r = &u.nearby[i];
    if (r->used && online_row(r->peer) == r)
      n++;
  }
  return n;
}
static void update_presence(void) {
  show(u.add_peer, !u.connected && !u.connecting);
  unsigned online = count_online();
  if (u.online_count != online) {
    u.online_count = online;
    redraw(u.rail_state);
  }
  if (u.page == PEERS)
    for (unsigned i = 0; i < u.peers_n; i++)
      redraw(u.paired[i]);
  if (u.page == PEERS && *u.peer) {
    sensitive(u.peer_connect, online_row(u.peer) && !u.connecting && !u.connected);
    sensitive(u.forget_button, !u.connected && !u.connecting);
  }
}
static void update_rail(void) {
  rail_controls();
  redraw(u.rail_state);
  update_presence();
}

static void go(enum page page) {
  if (u.page == PAGE_PICKER && page != PAGE_PICKER) {
    clear_preview();
    command("preview_pages", ",\"first\":0,\"serial\":%llu", ++picker.serial);
  }
  if ((u.page == COMPOSE || u.page == PIN) && page != u.page)
    keyboard(false);
  if (page != PIN)
    wipe();
  bool changed = u.page != page;
  u.page = page;
  navigation();
  update_presence();
  if (u.window && changed && page != PAGE_PICKER)
    g.set(u.pages, "page", (int)page, NULL);
}
static void finish(void) {
  if (u.closing)
    return;
  keyboard(false);
  wipe();
  u.closing = true;
  u.closing_at = now();
  u.done = true;
  if (u.window)
    g.gtk_main_quit();
}
// Let Pango keep the start and end, including the extension or peer marker.
static void row_label(W *w, const char *s) {
  setlabel(w, s);
  if (w) {
    W *child = c.child(w);
    if (child)
      g.set(child, "ellipsize", 2, "max-width-chars", 32, NULL);
  }
}
static void show(W *widget, bool visible);
static void page_number(enum page section, unsigned page, unsigned total,
                        bool more) {
  char number[40];
  if (total)
    snprintf(number, sizeof number, "%u / %u", page + 1, total);
  else
    snprintf(number, sizeof number, "第 %u 页", page + 1);
  setlabel(u.page_number[section], number);
  show(u.page_number[section], page || more);
}
static void render_near(void) {
  u.visible_n = 0;
  bool targets = u.chosen && !u.pairing && !u.export_pending;
  setlabel(u.near_title, targets     ? "发送至"
                         : u.pairing ? "配对新设备"
                                     : u.scanning && u.ble_only ? "附近设备 · 无线直连" : "附近设备");
  for (unsigned i = 0; i < 32; i++) {
    struct row *r = &u.nearby[i];
    if (r->used && (!targets || (r->automatic && r->enabled) || r->incoming))
      u.visible_near[u.visible_n++] = i;
  }
  if (u.near_page * NEAR >= u.visible_n)
    u.near_page = u.visible_n ? (u.visible_n - 1) / NEAR : 0;
  for (int i = 0; i < NEAR; i++) {
    unsigned pos = u.near_page * NEAR + i;
    if (pos >= u.visible_n) {
      show(u.device[i], false);
      continue;
    }
    struct row *r = &u.nearby[u.visible_near[pos]];
    char caption[sizeof r->label + sizeof r->marker + 2] = "";
    if (r->used) {
      bool conflict = false;
      for (int j = 0; j < 32; j++)
        if (&u.nearby[j] != r && u.nearby[j].used &&
            !strcmp(u.nearby[j].label, r->label))
          conflict = true;
      snprintf(caption, sizeof caption, "%s%s%s", r->label,
               conflict ? "  " : "", conflict ? r->marker : "");
    }
    row_label(u.device[i], caption);
    show(u.device[i], r->used);
    if (r->used)
      redraw(u.device[i]);
    sensitive(u.device[i], u.scanning && r->used && r->enabled);
  }
  show(u.refresh, !u.connecting && !u.radio_blocked);
  show(u.stop_connect, u.connecting);
  bool has = u.visible_n != 0;
  show(u.near_primary, !has);
  page_number(DISCOVER, u.near_page, (u.visible_n + NEAR - 1) / NEAR,
              u.visible_n > NEAR);
  update_presence();
  if (has && u.page == DISCOVER && !strcmp(u.feedback, "正在查找设备…"))
    status("%s", "");
}
static void show(W *widget, bool visible) {
  if (widget) {
    if (visible)
      g.gtk_widget_show(widget);
    else
      g.gtk_widget_hide(widget);
  }
}
static void draft_controls(void) {
  char label[64] = "选择文件";
  if (u.chosen)
    snprintf(label, sizeof label, "待发文件 (%llu)", u.chosen);
  for (int i = 0; i < 2; i++) {
    setlabel(u.draft[i], label);
    show(u.draft[i], !u.export_pending);
    sensitive(u.draft[i], !u.connecting);
  }
  show(u.send_now, u.chosen > 0);
  char action[64] = "完成";
  if (u.chosen && !u.outbox)
    snprintf(action, sizeof action, "%s (%llu)", u.connected ? "发送" : "完成",
             u.chosen);
  setlabel(u.send, action);
  setlabel(u.up, u.outbox ? "添加文件" : "上一级");
  render_near();
}
static void transfer_controls(void) {
  draft_controls();
  bool offer = *u.ticket != 0;
  bool active = active_transfer();
  bool sharing = u.export_pending && !offer && !u.file_active;
  bool dialog = sharing || offer || active;
  show(u.session_list, !dialog);
  show(u.session_dialog, dialog);
  show(u.dialog_buttons, sharing && !active);
  show(u.target_action, sharing && !active);
  show(picker.open, sharing && !active && !u.export_book && u.export_pages &&
                        u.export_pages <= PAGE_LIMIT);
  show(u.peer_label, offer || active);
  show(u.dismiss_share, sharing && !active && !u.export_book);
  show(u.export_title, sharing);
  show(u.offer, offer || (active && !sharing));
  setlabel(u.dialog_title, offer               ? "接收文件"
                           : active ? "文件传输"
                                               : "分享");
  show(u.receive_controls, offer);
  show(u.primary, sharing && !active);
  show(u.summary,
       u.export_pending && u.export_book && !active && !*u.ticket);
  show(u.switch_device, !active && !*u.ticket);
  setlabel(u.cancel_transfer, u.file_active ? "取消传输" : "取消本次导出");
  show(u.cancel_transfer, active);
  if (!u.file_active) {
    u.last_redraw = 0;
    u.percent = 0;
    u.file_stage = FILE_PREPARING;
    u.file_id[0] = 0;
  }
  show(u.bar, u.file_active && u.last_redraw && u.file_stage == FILE_STREAMING);
  navigation();
}
static void clear_offer(void) {
  memset(u.ticket, 0, sizeof(u.ticket));
  setlabel(u.offer, "");
  sensitive(u.accept, false);
  sensitive(u.reject, false);
  transfer_controls();
}
static void transfer_progress(const char *name, Number bytes, Number total) {
  if (!total || bytes > total)
    return;
  unsigned percent = bytes == total
                         ? 99
                         : (unsigned)(100.0 * (double)bytes / (double)total);
  if (!u.last_redraw || bytes < u.prior_bytes ||
      now() - u.last_redraw >= 1000 || bytes == total) {
    bool start = !u.last_redraw;
    long long elapsed = now() - u.last_redraw;
    double rate = !start && elapsed > 0 && bytes >= u.prior_bytes
                      ? (bytes - u.prior_bytes) * 1000.0 / elapsed / 1024.0
                      : 0;
    u.prior_bytes = bytes;
    u.percent = percent;
    u.last_redraw = now();
    if (start) {
      if (*name)
        setlabel(u.offer, name);
      transfer_controls();
    }
    if (u.bar)
      g.gtk_progress_bar_set_fraction((GtkProgressBar *)u.bar,
                                      (double)percent / 100.0);
    if (bytes == total)
      status("数据已传输，等待处理…");
    else if (start)
      status("正在传输 · %u%% · %llu / %llu KiB", percent, bytes / 1024,
             total / 1024);
    else
      status("%u%% · %llu / %llu KiB · %.0f KiB/s", percent, bytes / 1024,
             total / 1024, rate);
    redraw(u.bar);
  }
}
static void clear_rows(W **buttons) {
  for (int i = 0; i < ROWS; i++) {
    setlabel(buttons[i], "");
    sensitive(buttons[i], false);
    show(buttons[i], false);
  }
}
static void clear_export_title(void) {
  picker.saved = (struct page_set){0};
  setlabel(u.export_title, "");
  setlabel(u.near_export, "");
  show(u.near_export, false);
}
static const char *result_label(const char *result) {
  if (!strcmp(result, "sent"))
    return "已发送";
  if (!strcmp(result, "deleted")) return "已删除";
  if (!strcmp(result, "saved"))
    return "已保存";
  if (!strcmp(result, "failed"))
    return "失败";
  if (!strcmp(result, "rejected"))
    return "已拒绝";
  if (!strcmp(result, "cancelled"))
    return "已取消";
  if (!strcmp(result, "outcome_unknown"))
    return "待核实";
  return "未完成";
}
static const char *error_label(const char *message) {
  // Localized service errors contain actionable, source-specific information.
  if ((unsigned char)*message >= 0x80)
    return message;
  if (!strcmp(message, "busy"))
    return "正在处理另一项任务";
  if (!strcmp(message, "too_large"))
    return "文件超过 1 GiB";
  if (!strcmp(message, "unsupported_file_type") ||
      !strcmp(message, "unsupported"))
    return "文件格式不支持";
  if (!strcmp(message, "cancelled"))
    return "已取消";
  if (!strcmp(message, "rejected"))
    return "已拒绝";
  if (!strcmp(message, "expired") || !strcmp(message, "timeout"))
    return "操作超时";
  if (!strcmp(message, "length") || !strcmp(message, "hash") ||
      !strcmp(message, "mismatch"))
    return "文件校验失败";
  if (!strcmp(message, "space") || !strcmp(message, "no_space"))
    return "存储空间不足";
  if (!strcmp(message, "outcome_unknown"))
    return "保存结果待核实";
  if (!strcmp(message, "saved_with_teardown_error"))
    return "文件已保存，连接关闭异常";
  if (!strcmp(message, "authentication") || !strcmp(message, "auth"))
    return "身份验证失败";
  if (!strcmp(message, "unsafe_name") || !strcmp(message, "name"))
    return "文件名不支持";
  if (!strcmp(message, "missing") || !strcmp(message, "not_found"))
    return "来源文件不存在";
  if (!strcmp(message, "conflict"))
    return "文件请求冲突";
  if (!strcmp(message, "io"))
    return "文件读写失败";
  return "操作未完成，请重试";
}
static void warning_page(unsigned page) {
  if (page >= u.warn_total)
    return;
  u.warn_page = page;
  setlabel(u.export_warning, u.warnings[page]);
  page_number(EXPORT_CONFIRM, page, u.warn_total, u.warn_total > 1);
}
// Service sends at most 380 ASCII bytes of comma-separated page numbers.
// Bound each line independently of the firmware's GTK line-wrap heuristic.
static void warnings(const char *pages, Number unlocated) {
  u.warn_total = 0;
  do {
    char *out = u.warnings[u.warn_total++];
    const size_t cap = sizeof(u.warnings[0]);
    out[0] = 0;
    if (*pages && strlen(pages) <= 17) {
      snprintf(out, cap, "第 %s 页有笔迹无法导出", pages);
      pages += strlen(pages);
    } else if (*pages) {
      strcpy(out, "以下页面有笔迹无法导出");
      for (int i = 0; i < 4 && *pages; i++) {
        size_t len = strlen(pages);
        if (len > 28) {
          len = 28;
          while (len && pages[len] != ',')
            len--;
          if (!len)
            len = 28;
        }
        size_t used = strlen(out);
        snprintf(out + used, cap - used, "\n%.*s", (int)len, pages);
        pages += len;
        pages += strspn(pages, ", ");
      }
    }
    if (unlocated) {
      size_t used = strlen(out);
      snprintf(out + used, cap - used, "%s%llu 处标注无法定位",
               used ? "\n" : "", unlocated);
    }
    if (!*out)
      strcpy(out, "部分标注未能写入 PDF");
  } while (*pages && u.warn_total < sizeof(u.warnings) / sizeof(u.warnings[0]));
  warning_page(0);
}
static void history_item(struct row *r, const Packet *p, char *line, size_t n) {
  const char *name = STR(p, "name");
  time_t seconds = (time_t)number(p, "time");
  struct tm tm;
  char timestamp[32] = "";
  if (localtime_r(&seconds, &tm))
    strftime(timestamp, sizeof(timestamp), "%Y-%m-%d %H:%M", &tm);
  r->id = number(p, "receipt");
  r->incoming = YES(p, "received");
  snprintf(r->outcome, sizeof r->outcome, "%s", result_label(STR(p, "result")));
  snprintf(r->label, sizeof r->label, "%.255s", name);
  if (*STR(p, "peer"))
    snprintf(r->info, sizeof r->info, "%s    ·    %llu 字节    ·    %.255s",
             timestamp, number(p, "size"), STR(p, "peer"));
  else
    snprintf(r->info, sizeof r->info, "%s", timestamp);
  snprintf(line, n, "%.255s", name);
}
static void clear_recent(void) {
  u.recent_n = 0;
  for (int i = 0; i < 2; i++) {
    struct recent_list *list = &u.recent_view[i];
    for (int j = 0; j < RECENT; j++)
      show(list->rows[j], false);
    setlabel(list->empty, u.recent_ok ? "暂无传输记录" : "传输记录暂不可用");
    show(list->empty, true);
    show(list->more, false);
  }
}
static void discover(void) {
  if (!u.radio_blocked && !u.scan_pending && command("discover", "")) {
    u.scan_pending = true;
    setlabel(u.near_primary, "正在查找设备…");
  }
}
static void incoming(const Packet *p) {
  const char *event = STR(p, "event"), *name = STR(p, "name");
  Number gen = number(p, "gen"), row = number(p, "row");
  if (gen < generation)
    return;
  if (gen > generation) {
    generation = gen;
    memset(u.nearby, 0, sizeof(u.nearby));
    u.near_page = 0;
    render_near();
  }
#define IS(s) (!strcmp(event, (s)))
  if (IS("closed")) {
    u.done = true;
    return;
  }
  if (u.closing || IS("ack"))
    return;
  bool service_error = IS("error") && u.service_pending;
  if (service_error) {
    // Allow a retry even if saving the preference failed.
    u.service_pending = false;
    u.services_ready = true;
    rail_controls();
  }
  if (IS("idle") || IS("radio_blocked") || IS("scanning") || IS("error") || IS("session"))
    u.scan_pending = false;
  if (IS("hello") || IS("draft") || IS("selection") || IS("files")) {
    u.chosen = number(p, "count");
    u.revision = number(p, "revision");
    if (IS("files"))
      u.outbox = YES(p, "outbox");
    draft_controls();
  }
  if (IS("hello") && *STR(p, "version")) {
    snprintf(u.version, sizeof u.version, "Mercury %.24s", STR(p, "version"));
    redraw(u.rail_state);
  }
  if (IS("hello") || IS("local_name")) {
    if (*name) {
      snprintf(u.alias, sizeof u.alias, "%.48s", name);
      row_label(u.name_button, u.alias);
      redraw(u.name_button);
    }
    status("%s", "");
  } else if (IS("services")) {
    u.services_ready = true;
    u.service_pending = false;
    u.running[WIFI] = YES(p, "wifi_active");
    u.running[BLUETOOTH] = YES(p, "bluetooth_active");
    u.running[EXPORT] = YES(p, "exporting");
    if (!u.running[EXPORT])
      u.confirm_disable_until = 0;
    for (int i = 0; i < SERVICES; i++) {
      u.enabled[i] = YES(p, service_key[i]);
      redraw(u.service[i]);
    }
    update_rail();
  } else if (IS("overlay")) {
    u.overlay_enabled = YES(p, "enabled");
    u.overlay_ready = !YES(p, "starting");
    setlabel(u.overlay_button, u.overlay_enabled ? "悬浮按钮 ✓" : "悬浮按钮");
    rail_controls();
    redraw(u.overlay_button);
    if (*STR(p, "message"))
      status("%s", STR(p, "message"));
  } else if (IS("recent")) {
    u.free_bytes = number(p, "free");
    u.capacity = number(p, "total");
    u.recent_ok = YES(p, "available");
    clear_recent();
    update_rail();
  } else if (IS("recent_row") && u.recent_n < RECENT) {
    unsigned i = u.recent_n++;
    char line[320];
    history_item(&u.recent[i], p, line, sizeof line);
    for (int j = 0; j < 2; j++) {
      struct recent_list *list = &u.recent_view[j];
      show(list->empty, false);
      show(list->more, true);
      row_label(list->rows[i], line);
      show(list->rows[i], true);
      redraw(list->rows[i]);
    }
  } else if (IS("idle") || IS("radio_blocked")) {
    u.connected = false;
    u.scanning = false;
    u.connecting = false;
    u.radio_blocked = IS("radio_blocked");
    u.connected_id[0] = 0;
    u.connected_name[0] = 0;
    u.file_active = false;
    u.file_operation = 0;
    u.handoff_operation = 0;
    clear_offer();
    memset(u.nearby, 0, sizeof(u.nearby));
    render_near();
    update_rail();
    if (u.page != PEERS && u.page != HISTORY && u.page != FILES &&
        u.page != PAGE_PICKER)
      go(DISCOVER);
    setlabel(u.near_primary, u.radio_blocked ? "无线资源未释放" : "未发现设备");
  } else if (IS("scanning")) {
    memset(u.nearby, 0, sizeof(u.nearby));
    u.scanning = true;
    u.ble_only = YES(p, "ble_only");
    u.connecting = false;
    u.radio_blocked = false;
    u.handoff_operation = 0;
    u.scan_begin = now();
    setlabel(u.near_primary, u.ble_only ? "正在通过蓝牙查找设备…" : "正在查找设备…");
    u.near_page = 0;
    render_near();
    update_rail();
    if (u.page == DISCOVER &&
        (!strcmp(u.feedback, "正在断开…") || !strcmp(u.feedback, "连接中…") ||
         !strcmp(u.feedback, "正在验证…")))
      status("%s", "");
  } else if (IS("candidate") || IS("candidate_lost")) {
    struct row *slot = NULL;
    for (int i = 0; i < 32; i++) {
      struct row *r = &u.nearby[i];
      if (r->used && r->id == row) {
        slot = r;
        break;
      }
      if (!slot && !r->used)
        slot = r;
    }
    if (slot && IS("candidate_lost")) {
      if (slot->used) {
        struct row *end = &u.nearby[31];
        if (slot != end)
          memmove(slot, slot + 1, (size_t)(end - slot) * sizeof *slot);
        memset(end, 0, sizeof *end);
        render_near();
      }
    } else if (slot) {
      slot->used = true;
      slot->id = row;
      slot->enabled = YES(p, "enabled");
      snprintf(slot->label, sizeof(slot->label), "%.255s%s",
               *name ? name : "附近设备", u.ble_only && !YES(p, "direct") ? " · 仅局域网" : "");
      snprintf(slot->marker, sizeof(slot->marker), "%.23s", STR(p, "mark"));
      slot->automatic = YES(p, "paired");
      slot->forget_pending = YES(p, "forget_pending");
      slot->incoming = YES(p, "incoming");
      snprintf(slot->peer, sizeof slot->peer, "%.64s", STR(p, "peer"));
      render_near();
    }
  } else if (IS("display_pin")) {
    wipe();
    const char *digits = STR(p, "code");
    if (strlen(digits) != 6 || strspn(digits, "0123456789") != 6)
      return;
    u.display_pin = true;
    u.handoff_operation = number(p, "operation");
    u.expiry = now() + 1000 * (long long)(number(p, "seconds") > 60
                                              ? 60
                                              : number(p, "seconds"));
    keyboard(false);
    show(u.code, true);
    show(u.pin_entry, false);
    setlabel(u.code, digits);
    go(PIN);
    status("在另一台设备上输入配对码");
  } else if (IS("pin")) {
    show(u.code, false);
    show(u.pin_entry, true);
    wipe();
    u.handoff_operation = number(p, "operation");
    u.expiry = now() + 1000 * (long long)((number(p, "seconds") > 60
                                               ? 60
                                               : number(p, "seconds")));
    go(PIN);
    status("输入对方显示的六位码");
    open_keyboard(u.digits);
  } else if (IS("stage")) {
    u.scanning = false;
    u.connecting = true;
    u.handoff_operation = number(p, "operation");
    draft_controls();
    update_rail();
    sensitive(u.stop_connect, strcmp(name, "cleaning_up") != 0);
    if (u.page == PIN)
      go(DISCOVER);
    status("%s", !strcmp(name, "cleaning_up") ? "正在取消连接…"
                 : !strcmp(name, "forgetting") ? "正在等待对方确认解除配对…"
                 : !strcmp(name, "verifying") ? "正在验证已配对设备，请确认对方仍保留配对"
                                               : "正在连接…");
  } else if (IS("session") || IS("export_target")) {
    u.pairing = false;
    if (IS("session")) {
      u.connected = true;
      u.connecting = false;
      u.scanning = false;
      u.handoff_operation = 0;
    }
    snprintf(u.connected_id, sizeof u.connected_id, "%.64s", STR(p, "peer"));
    go(SESSION);
    clear_offer();
    snprintf(u.connected_name, sizeof(u.connected_name), "%.255s",
             *name ? name : STR(p, "peer"));
    update_rail();
    status("%s", "");
    page_caption();
    transfer_controls();
    setlabel(u.peer_label, u.connected_name);
    if (u.target_action)
      g.gtk_widget_queue_draw_area(u.target_action, 0, 0, 1800, 200);
    redraw(u.send_now);
    if (u.switch_device)
      g.gtk_widget_queue_draw_area(u.switch_device, 0, 0, 2400, 240);
  } else if (IS("waiting") || IS("file_preparing") || IS("file_batch_waiting") ||
             IS("file_rejecting")) {
    u.file_active = true;
    u.file_operation = number(p, "operation");
    u.file_stage = FILE_PREPARING;
    u.file_id[0] = 0;
    u.last_redraw = 0;
    u.percent = 0;
    clear_offer();
    setlabel(u.offer, name);
    if (u.page != SESSION)
      go(SESSION);
    status("%s", IS("waiting") ? "等待对方接收"
                 : IS("file_batch_waiting") ? "等待下一份文件…"
                 : IS("file_rejecting") ? "正在拒绝接收…"
                : YES(p, "received") ? "正在准备接收…" : "正在准备文件…");
  } else if (IS("sending")) {
    u.last_redraw = 0;
    u.percent = 0;
    u.file_stage = FILE_PREPARING;
    u.file_active = true;
    u.file_operation = number(p, "operation");
    char summary[64];
    snprintf(summary, sizeof summary, "%llu 个文件", number(p, "count"));
    setlabel(u.offer, summary);
    transfer_controls();
    go(SESSION);
    status("正在准备文件…");
  } else if (IS("file_offer")) {
    const char *ticket = STR(p, "transfer");
    if (strlen(ticket) != 32 || strspn(ticket, "0123456789abcdef") != 32)
      return;
    u.file_active = false;
    u.file_operation = number(p, "operation");
    memcpy(u.ticket, ticket, 33);
    char line[360];
    Number size = number(p, "size");
    if (size >= 1048576)
      snprintf(line, sizeof(line), "%.255s\n%.1f MiB", name, size / 1048576.0);
    else if (size >= 1024)
      snprintf(line, sizeof(line), "%.255s\n%.1f KiB", name, size / 1024.0);
    else
      snprintf(line, sizeof(line), "%.255s\n%llu 字节", name, size);
    setlabel(u.offer, line);
    sensitive(u.accept, true);
    sensitive(u.reject, true);
    transfer_controls();
    go(SESSION);
    status("%s", "");
  } else if (IS("file_progress")) {
    if (u.file_stage == FILE_STREAMING && !strcmp(u.file_id, STR(p, "transfer")))
      transfer_progress(name, number(p, "bytes"), number(p, "size"));
  } else if (IS("file_stage")) {
    const char *stage = STR(p, "stage");
    const char *id = STR(p, "transfer");
    if (strlen(id) != 32 || strspn(id, "0123456789abcdef") != 32)
      return;
    const char *caption;
    if (!strcmp(stage, "verifying")) {
      u.file_stage = FILE_VERIFYING;
      caption = "正在校验并保存…";
    } else if (!strcmp(stage, "awaiting_receipt")) {
      u.file_stage = FILE_AWAITING_RECEIPT;
      caption = "等待对方确认保存…";
    } else if (!strcmp(stage, "opening_pipe")) {
      u.file_stage = FILE_OPENING_PIPE;
      caption = "正在打开传输通道…";
    } else if (!strcmp(stage, "streaming")) {
      u.file_stage = FILE_STREAMING;
      caption = "正在传输…";
    } else {
      return;
    }
    memcpy(u.file_id, id, sizeof u.file_id);
    u.file_active = true;
    u.file_operation = number(p, "operation");
    memset(u.ticket, 0, sizeof u.ticket);
    setlabel(u.offer, name);
    u.last_redraw = 0;
    u.percent = 0;
    transfer_controls();
    if (u.page != SESSION)
      go(SESSION);
    status("%s", caption);
    if (u.file_stage == FILE_STREAMING)
      transfer_progress(name, number(p, "bytes"), number(p, "size"));
  } else if (IS("file_saved") || IS("file_sent")) {
    u.file_active = IS("file_saved") && YES(p, "more");
    u.file_operation = u.file_active ? number(p, "operation") : 0;
    u.file_stage = FILE_PREPARING;
    u.file_id[0] = 0;
    u.last_redraw = 0;
    clear_offer();
    const char *result = IS("file_saved") ? "已保存" : "对方已保存";
    if (u.file_active)
      status("%s · 已保存，等待下一份文件…", name);
    else if (u.export_pending)
      status("%s", result);
    else
      status("%s · %s", name, result);
  } else if (IS("selection")) {
    for (unsigned i = 0; i < u.books_n; i++)
      if (u.books[i].id == row) {
        u.books[i].selected = YES(p, "selected");
        redraw(u.files[i]);
      }
  } else if (IS("files")) {
    u.books_n = 0;
    u.book_page = (unsigned)number(p, "page");
    u.more_books = YES(p, "more");
    clear_rows(u.files);
    show(u.empty_files, true);
    page_number(FILES, u.book_page, (unsigned)number(p, "pages"), u.more_books);
    if (u.outbox && !u.chosen) {
      status("%s", "");
      go(u.connected ? SESSION : DISCOVER);
    } else {
      go(FILES);
      status("%s", name);
    }
  } else if (IS("file_row") && u.books_n < ROWS) {
    show(u.empty_files, false);
    unsigned i = u.books_n++;
    struct row *r = &u.books[i];
    r->id = row;
    r->dir = YES(p, "directory");
    r->selected = YES(p, "selected");
    snprintf(r->label, sizeof(r->label), "%s%s",
             YES(p, "missing") ? "失效 · " : "", name);
    // Avoid breaking a multibyte path if the intermediate label is truncated.
    row_label(u.files[i], strlen(name) > 480 ? name : r->label);
    show(u.files[i], true);
    sensitive(u.files[i], true);
  } else if (IS("forgotten")) {
    if (u.page == PEERS)
      command("paired", ",\"page\":%u", u.peer_page);
    status("%s", "已解除配对");
  } else if (IS("peers")) {
    for (int j = 0; j < ROWS; j++)
      show(u.peer_actions[j], false);
    u.peer[0] = 0;
    u.peers_n = 0;
    u.peer_page = (unsigned)number(p, "page");
    u.more_peers = YES(p, "more");
    clear_rows(u.paired);
    show(u.empty_peers, true);
    page_number(PEERS, u.peer_page, (unsigned)number(p, "pages"), u.more_peers);
    go(PEERS);
    status("%s", "");
  } else if (IS("peer") && u.peers_n < ROWS) {
    const char *peer = STR(p, "peer");
    if (strlen(peer) != 64 || strspn(peer, "0123456789abcdef") != 64)
      return;
    show(u.empty_peers, false);
    unsigned i = u.peers_n++;
    struct row *r = &u.peers[i];
    memcpy(r->peer, peer, 65);
    r->automatic = YES(p, "auto");
    r->forget_pending = YES(p, "forget_pending");
    snprintf(r->label, sizeof(r->label), "%.255s", *name ? name : "设备");
    struct row *near = online_row(peer);
    if (near && strcmp(near->label, r->label)) {
      snprintf(near->label, sizeof near->label, "%.255s", name);
      render_near();
    }
    if (u.connected && !strcmp(u.connected_id, peer) &&
        strcmp(u.connected_name, r->label)) {
      snprintf(u.connected_name, sizeof u.connected_name, "%.255s", name);
      setlabel(u.peer_label, u.connected_name);
      redraw(u.switch_device);
      redraw(u.target_action);
    }
    for (unsigned j = 0; j < u.peers_n; j++) {
      struct row *item = &u.peers[j];
      bool conflict = false;
      for (unsigned k = 0; k < u.peers_n; k++)
        if (j != k && !strcmp(item->label, u.peers[k].label))
          conflict = true;
      char caption[sizeof item->label + 10];
      snprintf(caption, sizeof(caption), "%s%s%.8s", item->label,
               conflict ? "  " : "", conflict ? item->peer : "");
      row_label(u.paired[j], caption);
      show(u.paired[j], true);
      redraw(u.paired[j]);
      sensitive(u.paired[j], true);
    }
  } else if (IS("history")) {
    u.clear_history_pending = false;
    u.inbox = YES(p, "inbox");
    setlabel(u.history_title, u.inbox ? "已收文件" : "传输历史");
    setlabel(u.empty_history, u.inbox ? "暂无已收文件" : "暂无传输记录");
    u.history_page = (unsigned)number(p, "page");
    u.more_history = YES(p, "more");
    u.history_n = 0;
    page_number(HISTORY, u.history_page, (unsigned)number(p, "pages"),
                u.more_history);
    u.receipt = 0;
    u.confirm_delete_until = 0;
    setlabel(u.history_delete, "删除文件");
    show(u.history_delete, u.inbox);
    sensitive(u.history_delete, false);
    show(u.history_clear, false);
    show(u.empty_history, true);
    for (unsigned i = 0; i < HISTORY_ROWS; i++) {
      setlabel(u.history_rows[i], "");
      sensitive(u.history_rows[i], false);
      show(u.history_rows[i], false);
    }
    go(HISTORY);
    status("%s", "");
  } else if (IS("history_row") && u.history_n < HISTORY_ROWS) {
    unsigned i = u.history_n++;
    show(u.history_clear, !u.inbox);
    show(u.empty_history, false);
    char line[320];
    struct row *r = &u.history_data[i];
    history_item(r, p, line, sizeof line);
    if (u.inbox) {
      Number size = number(p, "size");
      if (size >= 1048576)
        snprintf(r->outcome, sizeof r->outcome, "%.1f MiB", size / 1048576.0);
      else if (size >= 1024)
        snprintf(r->outcome, sizeof r->outcome, "%llu KiB", (size + 1023) / 1024);
      else
        snprintf(r->outcome, sizeof r->outcome, "%llu B", size);
    }
    row_label(u.history_rows[i], line);
    show(u.history_rows[i], true);
    redraw(u.history_rows[i]);
    sensitive(u.history_rows[i], true);
  } else if (IS("page_preview")) {
    picker_preview(p);
  } else if (IS("export")) {
    if (u.page == PAGE_PICKER)
      go(SESSION);
    picker.saved = (struct page_set){0};
    u.export_pending = true;
    if (u.connected)
      status("%s", "");
    u.export_book = !strcmp(STR(p, "mode"), "book");
    u.export_pages = number(p, "pages");
    snprintf(u.export_name, sizeof(u.export_name), "%.255s", name);
    page_caption();
    setlabel(u.export_title, u.export_name);
    transfer_controls();
    setlabel(u.near_export, u.export_name);
    show(u.near_export, true);
    if (u.connected)
      go(SESSION);
  } else if (IS("export_warning")) {
    u.exporting = false;
    u.export_operation = number(p, "operation");
    transfer_controls();
    status("%s", "");
    setlabel(u.warning_doc, *name ? name : u.export_name);
    if (*name)
      snprintf(u.export_name, sizeof(u.export_name), "%.255s", name);
    warnings(STR(p, "pages"), number(p, "unlocated"));
    go(EXPORT_CONFIRM);
  } else if (IS("export_queued")) {
    setlabel(u.offer, *name ? name : u.export_name);
    u.exporting = false;
    u.export_operation = 0;
    u.export_pending = false;
    u.export_book = false;
    u.export_pages = 0;
    u.export_name[0] = 0;
    u.file_active = true;
    u.file_operation = number(p, "operation");
    clear_export_title();
    setlabel(u.primary, "选择文件");
    transfer_controls();
    status("等待接收");
  } else if (IS("exporting")) {
    if (*name)
      setlabel(u.offer, name);
    u.exporting = true;
    u.export_operation = number(p, "operation");
    transfer_controls();
    status("%s", YES(p, "connecting") ? "PDF 已就绪，正在连接…" : "正在准备 PDF…");
    go(SESSION);
  } else if (IS("export_error")) {
    u.exporting = false;
    u.export_operation = 0;
    if (YES(p, "reset")) {
      u.export_pending = false;
      u.export_book = false;
      u.export_pages = 0;
      u.export_name[0] = 0;
      clear_export_title();
      setlabel(u.primary, "选择文件");
    }
    transfer_controls();
    status("%s", error_label(STR(p, "message")));
    go(u.connected || u.export_pending ? SESSION : DISCOVER);
  } else if (IS("file_error")) {
    u.file_active = false;
    u.file_operation = 0;
    clear_offer();
    status("%s", error_label(STR(p, "message")));
  } else if (IS("error")) {
    status("%s", error_label(STR(p, "message")));
  }
#undef IS
}
static gboolean packet_ready(GIOChannel *io, int flags, void *ctx) {
  (void)io;
  (void)ctx;
  for (unsigned i = 0; i < 32; i++) {
    Packet packet;
    int r = receive_packet(&packet);
    if (r == 1) {
      incoming(&packet);
      continue;
    }
    if (r < 0 || (flags & (G_IO_ERR | G_IO_HUP | G_IO_NVAL))) {
      u.done = true;
      if (u.window)
        g.gtk_main_quit();
      return 0;
    }
    break;
  }
  return 1;
}

enum action {
  EXIT = 1,
  NEAR_PREV,
  ADD_PEER,
  CONNECT_PAIRED,
  REFRESH,
  NEAR_NEXT,
  STOP,
  SUBMIT,
  PICK,
  ACCEPT,
  REJECT,
  CANCEL,
  DISCONNECT,
  BACK,
  PREVIOUS,
  NEXT,
  UP,
  SEND,
  FORGET,
  RENAME,
  EDIT_DONE,
  EDIT_BACK,
  HISTORY_LIST,
  HISTORY_DELETE,
  HISTORY_CLEAR,
  AUTO_RECEIVE,
  OVERLAY,
  EXPORT_ALLOW,
  EXPORT_SUMMARY,
  EXPORT_REJECT,
  NAV_BACK,
  CLOSE_SHARE,
  CHANGE_TARGET,
  DRAFT,
  SEND_NOW,
  OPEN_PAGES,
  PAGE_MODE,
  PAGE_OK,
  PAGE_ALL,
  PAGE_BACK,
  SERVICE_ROW = 50,
  TAB_ROW = 60,
  RECENT_ROW = 70,
  PAGE_TILE = 90,
  NEAR_ROW = 120,
  BOOK_ROW = 140,
  PEER_ROW = 160,
  ROW_END = 180,
  HISTORY_ROW = 240
};
static void text_count(W *widget, void *data) {
  (void)data;
  const char *text = g.text((GtkEntry *)widget);
  char counter[64];
  snprintf(counter, sizeof(counter), "%zu / %d UTF-8 字节", strlen(text), 48);
  setlabel(u.counter, counter);
}
static void compose(void) {
  u.editing = true;
  g.gtk_entry_set_max_length((GtkEntry *)u.entry, 48);
  g.gtk_entry_set_text((GtkEntry *)u.entry, u.alias);
  text_count(u.entry, NULL);
  status("%s", "");
  go(COMPOSE);
  open_keyboard(u.entry);
}
static void submit_alias(void) {
  const char *s = g.text((GtkEntry *)u.entry);
  char escaped[LIMIT + 1];
  if (!*s || strlen(s) > 48 || !escape(s, escaped, sizeof(escaped))) {
    status("内容为空或过长");
    return;
  }
  if (u.editing) {
    if (command("rename", ",\"name\":\"%s\"", escaped)) {
      go(u.connected ? SESSION : DISCOVER);
    }
  }
  clear_private(escaped, sizeof(escaped));
}
static void action(W *button, void *data) {
  // Let GTK finish its normal release (including its grab and pressed
  // state), but ignore any resulting clicked signal after a drag.
  if (button && u.suppress_click)
    return;
  int a = (int)(intptr_t)data;
  if (u.closing)
    return;
  if (a == OPEN_PAGES || u.page == PAGE_PICKER) {
    picker_action(a);
    return;
  }
  if (a != SERVICE_ROW + EXPORT)
    u.confirm_disable_until = 0;
  if (a != FORGET && u.forget) {
    setlabel(u.forget_button, "忘记设备");
    u.forget = false;
    u.confirm_forget_until = 0;
  }
  if (a != HISTORY_DELETE && (u.receipt || u.confirm_delete_until)) {
    u.confirm_delete_until = 0;
    setlabel(u.history_delete, "删除文件");
    show(u.history_delete, u.inbox);
    sensitive(u.history_delete, false);
    for (unsigned i = 0; i < u.history_n; ++i)
      if (u.history_data[i].id == u.receipt) redraw(u.history_rows[i]);
    u.receipt = 0;
  }
  if (a != HISTORY_CLEAR)
    u.clear_history_pending = false;
  if (a >= SERVICE_ROW && a < SERVICE_ROW + SERVICES) {
    int i = a - SERVICE_ROW;
    if (!u.services_ready)
      return;
    if (i == EXPORT && u.enabled[i] && (u.running[i] || u.exporting) &&
        now() >= u.confirm_disable_until) {
      u.confirm_disable_until = now() + 8000;
      status("再次点击笔记导出，将取消当前导出并关闭服务");
      return;
    }
    u.confirm_disable_until = 0;
    if (!busy())
      status("%s", "");
    if (command("services", ",\"service\":\"%s\",\"enabled\":%s",
                service_key[i], u.enabled[i] ? "false" : "true")) {
      u.services_ready = false;
      u.service_pending = true;
      rail_controls();
    }
  } else if (a >= TAB_ROW && a < TAB_ROW + SECTIONS) {
    if (busy())
      return;
    u.forget = false;
    u.clear_history_pending = false;
    status("%s", "");
    int section = a - TAB_ROW;
    if (section == TRANSFERS) {
      u.pairing = false;
      draft_controls();
      go(u.connected ? SESSION : DISCOVER);
    } else if (section == PAIRED)
      command("paired", ",\"page\":0");
    else
      command(section == RECEIVED ? "inbox" : "history", ",\"page\":0");
  } else if (a >= RECENT_ROW && (unsigned)(a - RECENT_ROW) < u.recent_n) {
    if (!busy())
      status("%s", u.recent[a - RECENT_ROW].label);
  } else if (a >= HISTORY_ROW && (unsigned)(a - HISTORY_ROW) < u.history_n) {
    u.clear_history_pending = false;
    struct row *r = &u.history_data[a - HISTORY_ROW];
    u.receipt = r->id;
    sensitive(u.history_delete, u.receipt != 0);
    show(u.history_delete, u.inbox || u.receipt != 0);
    redraw(u.history_rows[a - HISTORY_ROW]);
    if (u.inbox) status("%s", "");
    else status("%s · %s · %s", r->label, r->outcome, r->info);
  } else if (a >= NEAR_ROW && a < NEAR_ROW + NEAR) {
    unsigned pos = NEAR * u.near_page + a - NEAR_ROW;
    if (pos >= u.visible_n)
      return;
    struct row *r = &u.nearby[u.visible_near[pos]];
    if (u.scanning && !u.connecting && r->used && r->enabled) {
      if (u.chosen && r->automatic && !r->forget_pending && !u.pairing && !u.export_pending)
        command("send_to", ",\"row\":%llu,\"peer\":\"%s\",\"revision\":%llu",
                r->id, r->peer, u.revision);
      else
        command("select", ",\"row\":%llu", r->id);
    }
  } else if (a >= BOOK_ROW && (unsigned)(a - BOOK_ROW) < u.books_n) {
    struct row *r = &u.books[a - BOOK_ROW];
    if (u.outbox)
      command("remove_selected", ",\"row\":%llu,\"revision\":%llu", r->id,
              u.revision);
    else if (r->dir)
      command("open_dir", ",\"row\":%llu", r->id);
    else {
      command("toggle_book", ",\"row\":%llu", r->id);
    }
  } else if (a >= PEER_ROW && (unsigned)(a - PEER_ROW) < u.peers_n) {
    struct row *r = &u.peers[a - PEER_ROW];
    int i = a - PEER_ROW;
    bool expand = strcmp(u.peer, r->peer) != 0;
    status("%s", "");
    u.forget = false;
    for (int j = 0; j < ROWS; j++)
      show(u.peer_actions[j], expand && i == j);
    u.peer[0] = 0;
    if (expand) {
      memcpy(u.peer, r->peer, 65);
      u.auto_button = u.automatic[i];
      u.peer_connect = u.connect[i];
      u.forget_button = u.forget_action[i];
      setlabel(u.forget_button, r->forget_pending ? "立即重试" : "忘记设备");
      sensitive(u.auto_button, !r->forget_pending);
      if (r->forget_pending)
        status("%s", "等待对方确认解除配对，期间暂停收发文件");
      u.auto_checked = r->automatic;
      setlabel(u.auto_button, r->automatic ? "自动接收 ✓" : "自动接收");
      redraw(u.auto_button);
    }
    update_presence();
  } else
    switch (a) {
    case NAV_BACK: {
      int next = u.page == PIN ? STOP : u.page == COMPOSE ? EDIT_BACK : BACK;
      action(NULL, (void *)(intptr_t)next);
      break;
    }
    case ADD_PEER:
      if (u.connected || u.connecting)
        break;
      status("%s", "");
      u.near_page = 0;
      u.pairing = true;
      render_near();
      go(DISCOVER);
      if (!u.scanning)
        discover();
      break;
    case CONNECT_PAIRED: {
      struct row *r = online_row(u.peer);
      if (r && !u.connecting && command("select", ",\"row\":%llu", r->id))
        go(DISCOVER);
      break;
    }
    case CHANGE_TARGET:
      if (!active_transfer() && !*u.ticket && u.export_pending)
        command("disconnect", "");
      break;
    case CLOSE_SHARE:
    case EXIT:
      finish();
      break;
    case REFRESH:
      if (!u.connected && !u.connecting) {
        status("%s", "");
        discover();
      }
      break;
    case NEAR_PREV:
      if (u.near_page) {
        u.near_page--;
        render_near();
      }
      break;
    case NEAR_NEXT: {
      if ((u.near_page + 1) * NEAR < u.visible_n) {
        u.near_page++;
        render_near();
      }
      break;
    }
    case STOP:
      if (u.handoff_operation)
        command("cancel", ",\"operation\":%llu", u.handoff_operation);
      break;
    case SUBMIT:
      if (u.page == PIN && !u.display_pin && u.expiry > now() &&
          strlen(u.pin) == 6 && command("pin", ",\"code\":\"%s\"", u.pin)) {
        wipe();
        status("正在验证…");
      }
      break;
    case DRAFT:
      if (!u.connecting && !u.export_pending) {
        u.pairing = false;
        command(u.chosen ? "outbox" : "browse", ",\"page\":0");
      }
      break;
    case SEND_NOW:
      if (u.connected && u.chosen && !u.export_pending && !active_transfer())
        command("send_selected", ",\"peer\":\"%s\",\"revision\":%llu",
                u.connected_id, u.revision);
      break;
    case EXPORT_SUMMARY:
    case PICK:
      if (u.export_pending) {
        if (!u.export_book && picker.saved.count &&
            picker.saved.count < u.export_pages && !active_transfer()) {
          char mask[PAGE_LIMIT / 4 + 1];
          unsigned digits = (unsigned)((u.export_pages + 3) / 4);
          for (unsigned i = 0; i < digits; i++)
            mask[i] = "0123456789abcdef"[picker.saved.bits[i]];
          mask[digits] = 0;
          command("send_export", ",\"pages\":\"%s\"", mask);
          break;
        }
        const char *mode = u.export_book
                               ? (a == EXPORT_SUMMARY ? ",\"mode\":\"summary\""
                                                      : ",\"mode\":\"book\"")
                               : "";
        if (!active_transfer())
          command("send_export", mode);
      } else {
        command("browse", ",\"page\":0");
      }
      break;
    case REJECT:
    case ACCEPT:
      if (*u.ticket)
        command(a == ACCEPT ? "accept" : "reject", ",\"transfer\":\"%s\"",
                u.ticket);
      break;
    case CANCEL: {
      Number operation = u.file_active ? u.file_operation :
                         u.exporting ? u.export_operation : 0;
      if (operation && command("cancel", ",\"operation\":%llu", operation))
        status("已请求取消…");
      break;
    }
    case DISCONNECT:
      if (active_transfer() || *u.ticket) {
        status("请先结束当前任务");
        break;
      }
      command("disconnect", "");
      status("正在断开…");
      break;
    case BACK:
      u.clear_history_pending = false;
      status("%s", active_transfer() ? "传输中" : "");
      go(u.connected ? SESSION : DISCOVER);
      break;
    case NEXT:
    case PREVIOUS: {
      if (u.page == EXPORT_CONFIRM) {
        warning_page(a == NEXT ? u.warn_page + 1 : u.warn_page - 1);
        break;
      }
      bool files = u.page == FILES, history = u.page == HISTORY;
      unsigned page = history ? u.history_page
                      : files ? u.book_page
                              : u.peer_page;
      if (a == NEXT && (history ? u.more_history
                        : files ? u.more_books
                                : u.more_peers))
        page++;
      else if (a == PREVIOUS && page)
        page--;
      else
        break;
      command(history ? (u.inbox ? "inbox" : "history")
              : files ? (u.outbox ? "outbox" : "browse")
                      : "paired",
              ",\"page\":%u", page);
      break;
    }
    case UP:
      if (u.outbox)
        command("browse", ",\"page\":0");
      else
        command("up", "");
      break;
    case SEND:
      status("%s", "");
      if (u.chosen && u.connected && !u.outbox)
        command("send_selected", ",\"peer\":\"%s\",\"revision\":%llu",
                u.connected_id, u.revision);
      else
        go(u.connected ? SESSION : DISCOVER);
      break;
    case FORGET:
      if (!*u.peer || u.connected || u.connecting)
        break;
      for (unsigned i = 0; i < u.peers_n; i++)
        if (!strcmp(u.peers[i].peer, u.peer) && u.peers[i].forget_pending) {
          command("forget", ",\"peer\":\"%s\"", u.peer);
          return;
        }
      if (!u.forget || now() >= u.confirm_forget_until) {
        u.forget = true;
        u.confirm_forget_until = now() + 8000;
        setlabel(u.forget_button, "确认忘记");
        status("%s", "对方确认收到后，双方将解除配对");
      } else if (command("forget", ",\"peer\":\"%s\"", u.peer)) {
        u.forget = false;
        u.confirm_forget_until = 0;
        setlabel(u.forget_button, "忘记设备");
      }
      break;
    case RENAME:
      if (!busy())
        compose();
      break;
    case EDIT_DONE:
      submit_alias();
      break;
    case EDIT_BACK:
      go(u.connected ? SESSION : DISCOVER);
      break;
    case HISTORY_LIST:
      if (busy())
        break;
      u.clear_history_pending = false;
      command("history", ",\"page\":0");
      break;
    case HISTORY_DELETE:
      if (!u.receipt || busy() || u.page != HISTORY)
        break;
      if (now() < u.confirm_delete_until) {
        if (u.inbox)
          command("delete_inbox", ",\"row\":%llu,\"page\":%u", u.receipt, u.history_page);
        else
          command("delete_received", ",\"receipt\":%llu,\"page\":%u", u.receipt, u.history_page);
        u.confirm_delete_until = 0;
        u.receipt = 0;
        setlabel(u.history_delete, "删除文件");
        sensitive(u.history_delete, false);
        show(u.history_delete, u.inbox);
      } else {
        u.confirm_delete_until = now() + 8000;
        setlabel(u.history_delete, "确认删除");
        for (unsigned i = 0; i < u.history_n; ++i)
          if (u.history_data[i].id == u.receipt)
            status("删除 %s？", u.history_data[i].label);
      }
      break;
    case HISTORY_CLEAR:
      if (u.inbox || u.page != HISTORY) break;
      if (u.clear_history_pending) {
        u.clear_history_pending = false;
        command("clear_history", "");
      } else {
        u.clear_history_pending = true;
        status("再次点击清空历史");
      }
      break;
    case OVERLAY:
      if (u.overlay_ready && !busy() && u.services_ready && u.enabled[EXPORT]) {
        status("%s", "");
        command("overlay", ",\"enabled\":%s",
                u.overlay_enabled ? "false" : "true");
      }
      break;
    case AUTO_RECEIVE:
      for (unsigned i = 0; i < u.peers_n; i++)
        if (!strcmp(u.peers[i].peer, u.peer) && !u.peers[i].forget_pending) {
          struct row *r = &u.peers[i];
          if (command("auto_receive", ",\"peer\":\"%s\",\"enabled\":%s", u.peer,
                      r->automatic ? "false" : "true")) {
            r->automatic = !r->automatic;
            u.auto_checked = r->automatic;
            redraw(u.auto_button);
            redraw(u.paired[i]);
            setlabel(u.auto_button, r->automatic ? "自动接收 ✓" : "自动接收");
          }
        }
      break;
    case EXPORT_ALLOW:
    case EXPORT_REJECT:
      if (u.page == EXPORT_CONFIRM && u.export_operation)
        command("confirm_export", ",\"operation\":%llu,\"allow\":%s",
                u.export_operation, a == EXPORT_ALLOW ? "true" : "false");
      // Wait for the agent in case discovery just changed generation.
      break;
    default:
      break;
    }
}
#define CLICK(a) action(NULL, (void *)(intptr_t)(a))
static gboolean close_window(W *w, void *event, void *data) {
  (void)w;
  (void)event;
  (void)data;
  finish();
  return 1;
}
static void unmap(W *w, void *data) {
  (void)w;
  (void)data;
  if (!u.keyboard)
    finish();
}
static gboolean tick(void *ctx) {
  (void)ctx;
  keyboard_tick();
  if (ending)
    finish();
  if (raising && !u.closing) {
    raising = 0;
    g.present((GtkWindow *)u.window);
  }
  if (u.scanning && u.scan_begin && now() - u.scan_begin >= 5000) {
    u.scan_begin = 0;
    setlabel(u.near_primary, u.ble_only ? "蓝牙扫描中，暂未发现设备" : "未发现设备");
    update_rail();
  }
  if (u.confirm_disable_until && now() >= u.confirm_disable_until) {
    u.confirm_disable_until = 0;
    if (!strcmp(u.feedback, "再次点击笔记导出，将取消当前导出并关闭服务"))
      status("%s", "");
  }
  if (u.forget && now() >= u.confirm_forget_until) {
    u.forget = false;
    u.confirm_forget_until = 0;
    setlabel(u.forget_button, "忘记设备");
  }
  if (u.confirm_delete_until && now() >= u.confirm_delete_until) {
    u.confirm_delete_until = 0;
    setlabel(u.history_delete, "删除文件");
    if (u.page == HISTORY && !strncmp(u.feedback, "删除 ", strlen("删除 ")))
      status("%s", "");
  }
  if (u.expiry && now() >= u.expiry) {
    wipe();
    status("验证码已超时");
  }
  if (u.done || (u.closing && now() - u.closing_at > 15000)) {
    if (u.window)
      g.gtk_main_quit();
    return 0;
  }
  return 1;
}
static void track_drag(double x, double y) {
  if (fabs(x - u.touch_x) > 48 || fabs(y - u.touch_y) > 48)
    u.suppress_click = true;
}
static gboolean touch_down(W *widget, void *event, void *data) {
  int a = (int)(intptr_t)data;
  if (u.touch_at && widget == u.window && now() - u.touch_at < 100)
    return 0;
  u.suppress_click = false;
  u.sidebar_touch = (a >= TAB_ROW && a < TAB_ROW + SECTIONS) ||
                    (a >= SERVICE_ROW && a < SERVICE_ROW + SERVICES) ||
                    a == OVERLAY || a == RENAME;
  u.touch_page = u.page;
  u.touch_at = c.root_coords(event, &u.touch_x, &u.touch_y) ? now() : 0;
  return 0;
}
static gboolean touch_motion(W *widget, void *event, void *data) {
  (void)widget;
  (void)data;
  double x, y;
  if (u.touch_at && c.root_coords(event, &x, &y))
    track_drag(x, y);
  return 0;
}
static gboolean touch_up(W *widget, void *event, void *data) {
  (void)widget;
  (void)data;
  if (!u.touch_at)
    return 0;
  long long elapsed = now() - u.touch_at;
  u.touch_at = 0;
  double x, y;
  if (u.page != u.touch_page || !c.root_coords(event, &x, &y)) {
    u.suppress_click = true;
    return 0;
  }
  track_drag(x, y);
  if (!u.suppress_click || elapsed > 1500 || u.sidebar_touch)
    return 0;
  double dx = x - u.touch_x, dy = y - u.touch_y;
  if (fabs(dx) > 100 && fabs(dx) > fabs(dy)) {
    if (u.page == DISCOVER)
      CLICK(dx < 0 ? NEAR_NEXT : NEAR_PREV);
    else if (u.page == FILES || u.page == PEERS || u.page == HISTORY ||
             u.page == EXPORT_CONFIRM || u.page == PAGE_PICKER)
      CLICK(dx < 0 ? NEXT : PREVIOUS);
  } else if (u.page == PAGE_PICKER && fabs(dy) > 120 && fabs(dy) > fabs(dx)) {
    CLICK(dy < 0 ? NEXT : PREVIOUS);
  } else if (dy > 120 && u.page == DISCOVER && fabs(dx) < 100)
    CLICK(REFRESH);
  return 0;
}
static void gestures(W *widget, int a) {
  g.gtk_widget_add_events(widget, (1 << 8) | (1 << 9) | (1 << 4));
  g.g_signal_connect_data(widget, "button-press-event", (GCallback)touch_down,
                          (void *)(intptr_t)a, NULL, 0);
  g.g_signal_connect_data(widget, "motion-notify-event",
                          (GCallback)touch_motion, NULL, NULL, 0);
  g.g_signal_connect_data(widget, "button-release-event", (GCallback)touch_up,
                          NULL, NULL, 0);
}
static void pack(W *box, W *child, int fill) {
  g.gtk_box_pack_start((GtkBox *)box, child, fill, 1, 3);
}
static W *grid(W *parent, int rows, int cols, int expand) {
  W *t = g.gtk_table_new(rows, cols, 1);
  pack(parent, t, expand);
  return t;
}
#include "settings.h"
static W *footer(W *page) {
  W *box = c.hbox(1, 0);
  pack(page, box, 0);
  return box;
}
static void page_hint(enum page section, W *box) {
  pack(box, c.align(0, 0, 0, 0), 1);
  W *hint = u.page_number[section] = g.gtk_label_new("");
  g.gtk_widget_set_name(hint, "mercury-status");
  pack(box, hint, 0);
}
static W *button(W *t, int row, int col, const char *name, int a) {
  W *b = g.gtk_button_new_with_label(name);
  bool tab = a >= TAB_ROW && a < TAB_ROW + SECTIONS;
  bool entry = tab || (a >= SERVICE_ROW && a < SERVICE_ROW + SERVICES) ||
               (a >= RECENT_ROW && a < RECENT_ROW + RECENT) || a == OVERLAY ||
               a == AUTO_RECEIVE || a == RENAME || a == FORGET ||
               a == ADD_PEER || a == CONNECT_PAIRED || a == DISCONNECT ||
               a == PICK || a == SEND_NOW || a == DRAFT || a == EXPORT_REJECT ||
               a == EXPORT_ALLOW || a == EXPORT_SUMMARY || a == ACCEPT ||
               a == REJECT || a == CHANGE_TARGET || a == CLOSE_SHARE ||
               a == OPEN_PAGES || a == PAGE_OK || a == PAGE_MODE ||
               a == PAGE_BACK || a == PAGE_ALL ||
               a == CANCEL || (a >= NEAR_ROW && a < ROW_END) ||
               a >= HISTORY_ROW;
  int height = tab                              ? 132
               : (a >= BOOK_ROW && a < ROW_END) ? 100
                                                : (entry ? 122 : 90);
  g.set(b, "height-request", height, "relief", 2, "can-focus", 0, NULL);
  if (a >= PAGE_TILE && a < PAGE_TILE + PAGE_TILES)
    g.g_signal_connect_data(b, "expose-event", (GCallback)paint_tile,
                            (void *)(intptr_t)(a - PAGE_TILE), NULL, 0);
  else if (entry || a == NAV_BACK || a == EXIT)
    g.g_signal_connect_data(b, "expose-event", (GCallback)paint_control,
                            (void *)(intptr_t)a, NULL, 0);
  if (row < 0)
    pack(t, b, 1);
  else
    g.gtk_table_attach_defaults((GtkTable *)t, b, col, col + 1, row, row + 1);
  if ((a >= BOOK_ROW && a < ROW_END) || a >= HISTORY_ROW)
    g.set(b, "xalign", 0.0f, NULL);
  gestures(b, a);
  g.g_signal_connect_data(b, "clicked", (GCallback)action, (void *)(intptr_t)a,
                          NULL, 0);
  return b;
}
static W *page(void) {
  W *v = g.gtk_vbox_new(0, 8);
  g.gtk_notebook_append_page((GtkNotebook *)u.pages, v, NULL);
  return v;
}
static W *label(W *box, const char *text, int fill) {
  W *w = g.gtk_label_new(text);
  // GTK 2 on Scribe can reserve one full line per glyph when wrapping
  // before allocation. Newlines are explicit. Keep long basenames legible.
  g.set(w, "wrap", 0, "ellipsize", 2, "selectable", 0, NULL);
  pack(box, w, fill);
  return w;
}
#include "picker.h"
static void recent_block(W *parent, int which) {
  struct recent_list *list = &u.recent_view[which];
  W *gap = label(parent, "", 0);
  g.set(gap, "height-request", 55, NULL);
  W *t = grid(parent, 1, 8, 0);
  W *title = g.gtk_label_new("最近传输");
  g.set(title, "xalign", 0.0f, NULL);
  g.gtk_widget_set_name(title, "section-title");
  g.gtk_table_attach_defaults((GtkTable *)t, title, 0, 7, 0, 1);
  list->more = button(t, 0, 7, "全部", HISTORY_LIST);
  rule(parent);
  list->empty = label(parent, "暂无传输记录", 0);
  g.set(list->empty, "xalign", 0.0f, "height-request", 98, NULL);
  g.gtk_widget_set_name(list->empty, "mercury-status");
  t = grid(parent, RECENT, 1, 0);
  for (int i = 0; i < RECENT; i++)
    list->rows[i] = button(t, i, 0, "", RECENT_ROW + i);
}
static W *settings_body(W *v) {
  W *body = c.hbox(0, 0);
  pack(v, body, 1);
  u.sidebar = c.hbox(0, 0);
  pack(body, u.sidebar, 0);
  W *rail = g.gtk_vbox_new(0, 0);
  g.set(rail, "width-request", 335, NULL);
  pack(u.sidebar, rail, 0);
  W *t = grid(rail, SECTIONS, 1, 0);
  const char *const titles[SECTIONS] = {"文件传输", "已配对设备", "已收文件", "传输历史"};
  for (int i = 0; i < SECTIONS; i++)
    u.tabs[i] = button(t, i, 0, titles[i], TAB_ROW + i);
  label(rail, "", 1);
  t = grid(rail, 5, 1, 0);
  u.name_button = button(t, 0, 0, "本机名称", RENAME);
  const char *const names[] = {"Wi-Fi 待命", "蓝牙待命", "笔记导出"};
  for (int i = 0; i < SERVICES; i++)
    u.service[i] = button(t, 1 + i, 0, names[i], SERVICE_ROW + i);
  u.overlay_button = button(t, 4, 0, "悬浮按钮", OVERLAY);
  sensitive(u.overlay_button, false);
  u.rail_state = g.gtk_drawing_area_new();
  g.set(u.rail_state, "height-request", 277, NULL);
  g.gtk_widget_set_name(u.rail_state, "mercury-status");
  g.g_signal_connect_data(u.rail_state, "expose-event", (GCallback)rail_draw,
                          NULL, NULL, 0);
  pack(rail, u.rail_state, 0);
  W *line = g.gtk_drawing_area_new();
  g.set(line, "width-request", 2, NULL);
  g.g_signal_connect_data(line, "expose-event", (GCallback)rule_draw, NULL,
                          NULL, 0);
  pack(u.sidebar, line, 0);
  W *gap = g.gtk_label_new("");
  g.set(gap, "width-request", 21, NULL);
  pack(u.sidebar, gap, 0);
  return body;
}
static void entry_activate(W *widget, void *data) {
  (void)data;
  if (widget == u.digits && u.page == PIN)
    CLICK(SUBMIT);
  else if (widget == u.entry && u.page == COMPOSE)
    CLICK(EDIT_DONE);
}
static void attach_keyboard(W *entry) {
  g.g_signal_connect_data(entry, "button-press-event",
                          (GCallback)reopen_keyboard, NULL, NULL, 0);
  g.g_signal_connect_data(entry, "activate", (GCallback)entry_activate, NULL,
                          NULL, 0);
}
static void screen(void) {
  W *window = u.window = g.gtk_window_new(GTK_WINDOW_TOPLEVEL);
  g.gtk_window_set_title((GtkWindow *)window, TITLE);
  gestures(window, 0);
  g.gtk_window_set_default_size((GtkWindow *)window, c.screen_width(),
                                c.screen_height());
  g.gtk_container_set_border_width((GtkContainer *)window, 40);
  g.g_signal_connect_data(window, "delete-event", (GCallback)close_window, NULL,
                          NULL, 0);
  g.g_signal_connect_data(window, "unmap", (GCallback)unmap, NULL, NULL, 0);
  g.gtk_rc_parse_string(
      "style \"reader\" { font_name=\"Amazon Ember,STHeiti 10\" "
      "bg[NORMAL]=\"#ffffff\" fg[NORMAL]=\"#000000\" bg[PRELIGHT]=\"#ffffff\" "
      "bg[ACTIVE]=\"#d0d0d0\" } "
      "class \"*\" style \"reader\" "
      "style \"heading\" { font_name=\"Amazon Ember,STHeiti Bold 13\" } "
      "widget \"*mercury-title\" style \"heading\" widget \"*dialog-title\" "
      "style \"heading\" "
      "style \"section\" { font_name=\"Amazon Ember,STHeiti Bold 10\" } "
      "widget \"*section-title\" style \"section\" "
      "style \"note\" { font_name=\"Amazon Ember,STHeiti 9\" "
      "fg[NORMAL]=\"#363636\" } "
      "widget \"*mercury-status\" style \"note\" "
      "style \"digits\" { font_name=\"Amazon Ember Bold 20\" } "
      "widget \"*pair-code\" style \"digits\" ");
  W *root = g.gtk_vbox_new(0, 0);
  g.gtk_container_add((GtkContainer *)window, root);
  W *v = picker.main = g.gtk_vbox_new(0, 4);
  pack(root, v, 1);
  picker_screen(root);
  W *top = grid(v, 1, 12, 0);
  u.nav_back = button(top, 0, 0, "返回", NAV_BACK);
  u.head = g.gtk_label_new("Mercury");
  g.gtk_widget_set_name(u.head, "mercury-title");
  g.gtk_table_attach_defaults((GtkTable *)top, u.head, 1, 11, 0, 1);
  button(top, 0, 11, "关闭", EXIT);
  rule(v);
  u.status = label(v, "", 0);
  g.set(u.status, "xalign", 0.0f, NULL);
  g.gtk_widget_set_name(u.status, "mercury-status");
  W *body = settings_body(v);
  u.pages = g.gtk_notebook_new();
  g.set(u.pages, "show-tabs", 0, "show-border", 0, NULL);
  pack(body, u.pages, 1);
  W *p = page();
  u.near_export = label(p, "", 0);
  g.set(u.near_export, "xalign", 0.0f, NULL);
  W *t = grid(p, 1, 1, 0);
  u.draft[0] = button(t, 0, 0, "选择文件", DRAFT);
  t = grid(p, 1, 8, 0);
  W *near = u.near_title = g.gtk_label_new("附近设备");
  g.set(near, "xalign", 0.0f, NULL);
  g.gtk_widget_set_name(near, "section-title");
  g.gtk_table_attach_defaults((GtkTable *)t, near, 0, 7, 0, 1);
  u.refresh = button(t, 0, 7, "刷新", REFRESH);
  u.stop_connect = button(t, 0, 7, "取消", STOP);
  rule(p);
  u.near_primary = label(p, "正在查找设备…", 0);
  g.set(u.near_primary, "xalign", 0.0f, "height-request", 98, NULL);
  g.gtk_widget_set_name(u.near_primary, "mercury-status");
  t = g.gtk_table_new(NEAR, 1, 0);
  pack(p, t, 0);
  for (int i = 0; i < NEAR; i++)
    u.device[i] = button(t, i, 0, "", NEAR_ROW + i);
  recent_block(p, 0);
  page_hint(DISCOVER, p);
  p = page();
  u.code = label(p, "", 0);
  g.set(u.code, "height-request", 200, NULL);
  g.gtk_widget_set_name(u.code, "pair-code");
  u.pin_entry = g.gtk_vbox_new(0, 0);
  pack(p, u.pin_entry, 0);
  p = u.pin_entry;
  u.digits = g.gtk_entry_new();
  g.gtk_widget_set_name(u.digits, "pair-code");
  g.set(u.digits, "height-request", 156, "width-chars", 6, "xalign", 0.5f,
        "visibility", 1, NULL);
  g.gtk_entry_set_max_length((GtkEntry *)u.digits, 6);
  attach_keyboard(u.digits);
  g.g_signal_connect_data(u.digits, "insert-text", (GCallback)filter_digits,
                          NULL, NULL, 0);
  g.g_signal_connect_data(u.digits, "changed", (GCallback)pin_changed, NULL,
                          NULL, 0);
  pack(p, u.digits, 0);
  t = grid(p, 1, 1, 0);
  u.submit = button(t, 0, 0, "确认", SUBMIT);
  p = page();
  u.session_list = g.gtk_vbox_new(0, 0);
  pack(p, u.session_list, 0);
  t = g.gtk_table_new(3, 1, 0);
  pack(u.session_list, t, 0);
  u.draft[1] = button(t, 0, 0, "选择文件", DRAFT);
  u.send_now = button(t, 1, 0, "发送至", SEND_NOW);
  u.switch_device = button(t, 2, 0, "切换设备", DISCONNECT);

  u.session_dialog = g.gtk_vbox_new(0, 0);
  pack(p, u.session_dialog, 0);
  W *sheet = panel(u.session_dialog, &u.dialog_title, "分享");
  u.export_title = label(sheet, "", 0);
  u.offer = label(sheet, "", 0);
  u.peer_label = label(sheet, "", 0);
  g.set(u.export_title, "xalign", 0.0f, "max-width-chars", 26, NULL);
  g.set(u.offer, "xalign", 0.0f, "max-width-chars", 26, NULL);
  g.set(u.peer_label, "xalign", 0.0f, "max-width-chars", 26, NULL);
  g.gtk_widget_set_name(u.peer_label, "mercury-status");
  u.target_action = button(footer(sheet), -1, 0, "发送至", CHANGE_TARGET);
  picker.open = button(footer(sheet), -1, 0, "选择页面", OPEN_PAGES);
  u.bar = g.gtk_progress_bar_new();
  g.set(u.bar, "height-request", 69, NULL);
  g.gtk_widget_set_name(u.bar, "mercury-status");
  g.g_signal_connect_data(u.bar, "expose-event", (GCallback)progress_draw, NULL,
                          NULL, 0);
  pack(sheet, u.bar, 0);
  t = u.receive_controls = footer(sheet);
  u.reject = button(t, -1, 0, "拒绝", REJECT);
  u.accept = button(t, -1, 1, "接收", ACCEPT);
  t = u.dialog_buttons = footer(sheet);
  u.dismiss_share = button(t, -1, 0, "取消", CLOSE_SHARE);
  u.summary = button(t, -1, 1, "标注汇总", EXPORT_SUMMARY);
  u.primary = button(t, -1, 2, "发送", PICK);
  t = footer(sheet);
  u.cancel_transfer = button(t, -1, 1, "取消任务", CANCEL);
  recent_block(p, 1);
  label(p, "", 1);
  p = page();
  u.entry = g.gtk_entry_new();
  attach_keyboard(u.entry);
  g.set(u.entry, "height-request", 90, "truncate-multiline", 0, NULL);
  pack(p, u.entry, 0);
  u.counter = label(p, "", 0);
  g.g_signal_connect_data(u.entry, "changed", (GCallback)text_count, NULL, NULL,
                          0);
  t = grid(p, 1, 1, 0);
  button(t, 0, 0, "保存", EDIT_DONE);
  p = page();
  t = grid(p, 1, 2, 0);
  u.up = button(t, 0, 0, "上一级", UP);
  u.send = button(t, 0, 1, "完成", SEND);
  rule(p);
  u.empty_files = label(p, "此文件夹中没有可发送的文档", 0);
  t = grid(p, ROWS, 1, 0);
  for (int i = 0; i < ROWS; i++)
    u.files[i] = button(t, i, 0, "—", BOOK_ROW + i);
  page_hint(FILES, p);
  p = page();
  t = grid(p, 1, 1, 0);
  u.add_peer = button(t, 0, 0, "配对新设备", ADD_PEER);
  u.empty_peers = label(p, "暂无已配对设备", 0);
  t = g.gtk_table_new(ROWS * 2, 1, 0);
  pack(p, t, 0);
  for (int i = 0; i < ROWS; i++) {
    u.paired[i] = button(t, 2 * i, 0, "—", PEER_ROW + i);
    W *actions = u.peer_actions[i] = c.hbox(1, 0);
    g.gtk_table_attach_defaults((GtkTable *)t, actions, 0, 1, 2 * i + 1,
                                2 * i + 2);
    u.connect[i] = button(actions, -1, 0, "连接设备", CONNECT_PAIRED);
    u.automatic[i] = button(actions, -1, 0, "自动接收", AUTO_RECEIVE);
    u.forget_action[i] = button(actions, -1, 0, "忘记设备", FORGET);
  }
  page_hint(PEERS, p);
  p = page();
  t = grid(p, 1, 8, 0);
  W *history_label = u.history_title = g.gtk_label_new("传输历史");
  g.gtk_widget_set_name(history_label, "section-title");
  g.set(history_label, "xalign", 0.0f, NULL);
  g.gtk_table_attach_defaults((GtkTable *)t, history_label, 0, 5, 0, 1);
  u.history_delete = button(t, 0, 5, "删除文件", HISTORY_DELETE);
  g.set(u.history_delete, "width-request", 214, NULL);
  u.history_clear = button(t, 0, 7, "清空", HISTORY_CLEAR);
  rule(p);
  u.empty_history = label(p, "暂无传输记录", 0);
  W *empty[] = {u.empty_files, u.empty_peers, u.empty_history};
  for (int i = 0; i < 3; i++) {
    g.set(empty[i], "xalign", 0.0f, "height-request", 98, NULL);
    g.gtk_widget_set_name(empty[i], "mercury-status");
  }
  t = grid(p, HISTORY_ROWS, 1, 0);
  for (int i = 0; i < HISTORY_ROWS; i++)
    u.history_rows[i] = button(t, i, 0, "", HISTORY_ROW + i);
  page_hint(HISTORY, p);
  p = page();
  u.warn_wrap = g.gtk_vbox_new(0, 0);
  pack(p, u.warn_wrap, 0);
  sheet = panel(u.warn_wrap, &u.warning_title, "部分标注无法导出");
  u.warning_doc = label(sheet, "", 0);
  g.set(u.warning_doc, "xalign", 0.0f, "max-width-chars", 25, NULL);
  u.export_warning = label(sheet, "", 0);
  g.set(u.export_warning, "xalign", 0.0f, "max-width-chars", 25, NULL);
  W *warning_note = label(sheet, "继续发送的 PDF 将缺少这些标注。", 0);
  g.set(warning_note, "xalign", 0.0f, NULL);
  g.gtk_widget_set_name(warning_note, "mercury-status");
  t = footer(sheet);
  button(t, -1, 0, "取消", EXPORT_REJECT);
  button(t, -1, 1, "仍然发送", EXPORT_ALLOW);
  page_hint(EXPORT_CONFIRM, p);
  clear_offer();
  render_near();
  g.gtk_widget_show_all(root);
  for (int i = 0; i < ROWS; i++)
    show(u.peer_actions[i], false);
  for (int i = 0; i < PAGES; i++)
    show(u.page_number[i], false);
  u.recent_ok = true;
  clear_recent();
  show(u.near_export, false);
  for (int i = 0; i < 3; i++)
    show(empty[i], false);
  show(u.status, false);
  render_near();
  transfer_controls();
  go(DISCOVER);
  g.gtk_widget_show(window);
}

static bool start_agent(void) {
  struct sockaddr_un address = {.sun_family = AF_UNIX,
                                .sun_path =
                                    "/pdata/mercury/mercury.sock"};
  long long until = now() + 3000;
  do {
    channel = socket(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0);
    if (channel >= 0 &&
        connect(channel, (struct sockaddr *)&address, sizeof(address)) == 0)
      return fcntl(channel, F_SETFL, O_NONBLOCK) == 0 && post("hello", "");
    if (channel >= 0)
      close(channel);
    channel = -1;
    usleep(100000);
  } while (now() < until && !ending);
  return false;
}
static bool stop_agent(void) {
  if (channel >= 0)
    close(channel);
  channel = -1;
  return true;
}
int main(int argc, char **argv) {
  signal(SIGTERM, signal_ui);
  signal(SIGINT, signal_ui);
  signal(SIGHUP, signal_ui);
  signal(SIGUSR1, signal_ui);
  signal(SIGPIPE, SIG_IGN);
  void *glib = load_library("libglib-2.0.so.0");
  void *object = load_library("libgobject-2.0.so.0");
  void *gdk = load_library("libgdk-x11-2.0.so.0");
  void *gtk = load_library("libgtk-x11-2.0.so.0");
  if (!resolve_api(&g, glib, object, gdk, gtk) || !load_cairo() ||
      !g.gtk_init_check(&argc, &argv))
    return 2;
  if (!start_agent()) {
    stop_agent();
    return 3;
  }
  GIOChannel *io = g.g_io_channel_unix_new(channel);
  if (!io) {
    stop_agent();
    return 4;
  }
  g.g_io_add_watch(io, G_IO_IN | G_IO_HUP | G_IO_ERR | G_IO_NVAL, packet_ready,
                   NULL);
  g.g_timeout_add(200, tick, NULL);
  screen();
  g.gtk_main();
  u.closing = true;
  keyboard(false);
  while (u.lipc > 0) {
    keyboard_tick();
    usleep(10000);
  }
  wipe();
  clear_preview();
  g.g_io_channel_unref(io);
  g.gtk_widget_destroy(u.window);
  return stop_agent() && u.done ? 0 : 5;
}
