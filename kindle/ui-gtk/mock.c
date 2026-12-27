// A headless GTK controller test. All requests travel through a real seqpacket
// pair.
#define MERCURY_DISTRIBUTION 1
#define main desktop_entry
#include "main.c"
#undef main
#include <assert.h>
static int mock;
static void event(const char *s) {
  assert(send(mock, s, strlen(s), 0) == (ssize_t)strlen(s));
  assert(packet_ready(NULL, G_IO_IN, NULL));
}
static Packet p;
static Number last_request;
static void read_request(const char *op) {
  ssize_t n = recv(mock, p.data, LIMIT, MSG_DONTWAIT);
  assert(n > 0 && parse(&p, (size_t)n));
  assert(!strcmp(STR(&p, "op"), op) && number(&p, "id") == ++last_request);
}
static int mock_coords(void *event, double *x, double *y) {
  double *xy = event;
  *x = xy[0];
  *y = xy[1];
  return 1;
}
// GTK may still emit clicked while releasing a pressed button.
static void swipe(int a, int dx, int dy) {
  W *source = (W *)&p;
  void *data = (void *)(intptr_t)a;
  double point[] = {800, 800};
  touch_down(source, point, data);
  point[0] += dx;
  point[1] += dy;
  touch_motion(source, point, data);
  touch_up(source, point, data);
  assert(u.suppress_click);
  action(source, data);
}
static void no_request(void) {
  char b;
  assert(recv(mock, &b, 1, MSG_DONTWAIT) < 0 && errno == EAGAIN);
}
int main(void) {
  c.root_coords = mock_coords;
  int ends[2];
  assert(socketpair(AF_UNIX, SOCK_SEQPACKET, 0, ends) == 0);
  channel = ends[0];
  mock = ends[1];
  event("{\"v\":1,\"gen\":0,\"event\":\"hello\",\"locale\":\"zh-CN\"}");
  event("{\"v\":1,\"gen\":0,\"event\":\"idle\"}");
  no_request();
  CLICK(TAB_ROW + PREFERENCES);
  assert(u.page == SETTINGS && chinese);
  CLICK(LANGUAGE_ROW + 1);
  read_request("language");
  assert(!strcmp(STR(&p, "language"), "en"));
  event("{\"v\":1,\"gen\":0,\"event\":\"language\",\"language\":\"en\",\"locale\":\"en\"}");
  assert(!chinese && u.language_id == 1);
  char label[64];
  batch_label(label, sizeof label, 1);
  assert(!strcmp(label, "1 file"));
  batch_label(label, sizeof label, 2);
  assert(!strcmp(label, "2 files"));
  CLICK(INSTALL_UPDATE);
  no_request();
  CLICK(CHECK_UPDATE);
  read_request("check_update");
  assert(u.checking_update);
  CLICK(CHECK_UPDATE);
  no_request();
  event("{\"v\":1,\"gen\":0,\"event\":\"update\",\"state\":\"available\","
        "\"version\":\"2.0.0\",\"notes\":\"New version\\n- Fixed an issue\"}");
  assert(!u.checking_update && !u.installing && u.update_message == TXT_available);
  assert(strstr(u.notes, "Fixed an issue"));
  CLICK(INSTALL_UPDATE);
  read_request("install_update");
  assert(!strcmp(STR(&p, "version"), "2.0.0") && u.installing);
  CLICK(INSTALL_UPDATE);
  no_request();
  event("{\"v\":1,\"gen\":0,\"event\":\"update\",\"state\":\"source\"}");
  assert(!u.installing && !*u.update_version && u.update_message == TXT_update_source);
  CLICK(INSTALL_UPDATE);
  no_request();
  event("{\"v\":1,\"gen\":0,\"event\":\"update\",\"state\":\"busy\"}");
  assert(u.update_message == TXT_update_busy);
  CLICK(LANGUAGE_ROW + 2);
  read_request("language");
  assert(!strcmp(STR(&p, "language"), "zh-CN"));
  event("{\"v\":1,\"gen\":0,\"event\":\"language\",\"language\":\"zh-CN\",\"locale\":\"zh-CN\"}");
  assert(chinese && u.language_id == 2);
  batch_label(label, sizeof label, 2);
  assert(!strcmp(label, "2 个文件"));
  CLICK(TAB_ROW + TRANSFERS);
  puts("PASS language switch, release notes, exact confirmation, busy and source errors");
  CLICK(REFRESH);
  read_request("discover");
  CLICK(REFRESH);
  no_request();
  event("{\"v\":1,\"gen\":0,\"event\":\"services\",\"wifi\":true,\"bluetooth\":"
        "true,\"export\":true}");
  assert(!*STR(&p, "network"));
  event("{\"v\":1,\"gen\":0,\"event\":\"overlay\",\"enabled\":false,"
        "\"starting\":true}");
  CLICK(OVERLAY);
  assert(!u.overlay_ready);
  event("{\"v\":1,\"gen\":0,\"event\":\"overlay\",\"enabled\":true,"
        "\"starting\":false}");
  CLICK(OVERLAY);
  read_request("overlay");
  assert(!YES(&p, "enabled") && u.overlay_enabled);
  event("{\"v\":1,\"gen\":0,\"event\":\"overlay\",\"enabled\":false,"
        "\"starting\":false}");
  CLICK(OVERLAY);
  read_request("overlay");
  assert(YES(&p, "enabled") && !u.overlay_enabled);
  event("{\"v\":1,\"gen\":0,\"event\":\"overlay\",\"enabled\":true,"
        "\"starting\":false}");
  assert(u.page == DISCOVER && u.overlay_enabled);
  puts("PASS integrated overlay toggle waits for service state");
  event("{\"v\":1,\"gen\":0,\"event\":\"services\",\"wifi\":true,\"bluetooth\":"
        "false,\"export\":true,\"bluetooth_active\":true}");
  assert(u.services_ready && !u.enabled[BLUETOOTH] && u.running[BLUETOOTH]);
  CLICK(SERVICE_ROW + BLUETOOTH);
  read_request("services");
  assert(!strcmp(STR(&p, "service"), "bluetooth") && YES(&p, "enabled"));
  CLICK(SERVICE_ROW + WIFI);
  assert(!u.services_ready);
  event("{\"v\":1,\"gen\":0,\"event\":\"services\",\"wifi\":true,\"bluetooth\":"
        "true,\"export\":true}");
  CLICK(SERVICE_ROW + EXPORT);
  read_request("services");
  assert(!strcmp(STR(&p, "service"), "export") && !YES(&p, "enabled"));
  event("{\"v\":1,\"gen\":0,\"event\":\"services\",\"wifi\":true,\"bluetooth\":"
        "true,\"export\":false}");
  event("{\"v\":1,\"gen\":1,\"event\":\"scanning\"}");
  event("{\"v\":1,\"gen\":1,\"event\":\"recent\",\"total\":28893708288,"
        "\"free\":16564199424,\"available\":true}");
  event("{\"v\":1,\"gen\":1,\"event\":\"recent_row\",\"name\":\"课堂讲义.pdf\","
        "\"received\":false,\"result\":\"sent\",\"size\":3766838,\"time\":"
        "1707721990,\"peer\":\"Windows\"}");
  assert(u.capacity > u.free_bytes && u.recent_n == 1 &&
         !strcmp(u.recent[0].outcome, "已发送"));
  for (int i = 0; i < NEAR + 1; i++) {
    char item[180];
    snprintf(item, sizeof item,
             "{\"v\":1,\"gen\":1,\"event\":\"candidate\",\"row\":%d,"
             "\"enabled\":true,\"name\":\"PC\"}",
             i + 1);
    event(item);
  }
  swipe(NEAR_ROW, 240, 0);
  assert(!u.near_page && u.tab == TRANSFERS);
  swipe(SERVICE_ROW + WIFI, -240, 0);
  assert(!u.near_page && u.services_ready);
  swipe(NEAR_ROW, -240, 10);
  assert(u.near_page == 1);
  swipe(NEAR_ROW, -240, 0);
  assert(u.near_page == 1);
  swipe(NEAR_ROW, 240, 0);
  assert(!u.near_page);
  swipe(TAB_ROW + LOG, 200, 0);
  assert(u.tab == TRANSFERS);
  no_request();
  puts("PASS nearby page boundaries and no accidental row, service or tab "
       "clicks");
  CLICK(RECENT_ROW);
  assert(strstr(u.feedback, "课堂讲义.pdf"));
  assert(u.page == DISCOVER);
  CLICK(TAB_ROW + PAIRED);
  read_request("paired");
  event("{\"v\":1,\"gen\":1,\"event\":\"peers\",\"page\":0,\"more\":false}");
  event("{\"v\":1,\"gen\":1,\"event\":\"peer\",\"name\":\"Windows\",\"peer\":"
        "\"0123456789012345678901234567890101234567890123456789012345678901\","
        "\"auto\":true}");
  event("{\"v\":1,\"gen\":1,\"event\":\"peer\",\"name\":\"Android\",\"peer\":"
        "\"1098765432109876543210987654321010987654321098765432109876543210\","
        "\"auto\":false,\"forget_pending\":true}");
  event("{\"v\":1,\"gen\":1,\"event\":\"scanning\"}");
  assert(u.tab == PAIRED && u.page == PEERS && u.peers_n == 2);
  swipe(PEER_ROW, 240, 0);
  assert(!*u.peer && u.tab == PAIRED);
  no_request();
  u.more_peers = true;
  swipe(PEER_ROW, -240, 0);
  read_request("paired");
  assert(number(&p, "page") == 1 && !*u.peer);
  u.more_peers = false;
  u.scan_begin = 0;
  assert(!strcmp(presence(u.peers[0].peer), "未发现"));
  event(
      "{\"v\":1,\"gen\":1,\"event\":\"candidate\",\"row\":1,\"enabled\":true,"
      "\"paired\":true,\"name\":\"Windows\",\"peer\":"
      "\"0123456789012345678901234567890101234567890123456789012345678901\"}");
  assert(u.online_count == 1);
  assert(!strcmp(presence(u.peers[0].peer), "在线"));
  CLICK(ADD_PEER);
  assert(u.page == DISCOVER);
  go(PEERS);
  assert(!strcmp(presence(u.peers[1].peer), "未发现"));
  CLICK(PEER_ROW + 1);
  assert(u.peers[1].forget_pending && strstr(u.feedback, "等待对方确认"));
  CLICK(AUTO_RECEIVE);
  no_request();
  CLICK(FORGET);
  read_request("forget");
  assert(!strcmp(STR(&p, "peer"), u.peers[1].peer));
  CLICK(PEER_ROW);
  CLICK(CONNECT_PAIRED);
  read_request("select");
  assert(number(&p, "row") == 1);
  event("{\"v\":1,\"gen\":1,\"event\":\"candidate_lost\",\"row\":1}");
  assert(!strcmp(presence(u.peers[0].peer), "未发现"));
  assert(!u.online_count);
  go(PEERS);
  event("{\"v\":1,\"gen\":1,\"event\":\"forgotten\"}");
  read_request("paired");
  CLICK(TAB_ROW + TRANSFERS);
  assert(u.page == DISCOVER);
  swipe(NEAR_ROW, 0, 240);
  read_request("discover");
  event("{\"v\":1,\"gen\":1,\"event\":\"scanning\"}");
  assert(!*STR(&p, "network"));
  puts("PASS side tabs, recent transfers, presence and route-free discovery");
  event("{\"v\":1,\"gen\":1,\"event\":\"candidate\",\"row\":7,\"enabled\":true,"
        "\"name\":\"A\\\"B\"}");
  event("{\"v\":1,\"gen\":0,\"event\":\"candidate_lost\",\"row\":7}");
  CLICK(NEAR_ROW);
  read_request("select");
  assert(number(&p, "row") == 7 && number(&p, "gen") == 1);
  puts("PASS discovery and stale generation");
  event("{\"v\":1,\"gen\":1,\"event\":\"stage\",\"name\":\"verifying\"}");
  assert(u.connecting && strstr(u.feedback, "已配对设备"));
  event("{\"v\":1,\"gen\":1,\"event\":\"stage\",\"name\":\"forgetting\"}");
  assert(u.connecting && strstr(u.feedback, "确认解除配对"));
  event("{\"v\":1,\"gen\":1,\"event\":\"pin\",\"seconds\":59}");
  pin_text("12345a");
  assert(!*u.pin);
  pin_text("012345");
  assert(!strcmp(u.pin, "012345"));
  CLICK(SUBMIT);
  read_request("pin");
  assert(!strcmp(STR(&p, "code"), "012345") && !*u.pin);
  event("{\"v\":1,\"gen\":1,\"event\":\"pin\",\"seconds\":1}");
  pin_text("7");
  u.expiry = 1;
  tick(NULL);
  no_request();
  assert(!*u.pin);
  event("{\"v\":1,\"gen\":1,\"event\":\"display_pin\",\"operation\":7,\"seconds\":59,\"code\":"
        "\"032319\"}");
  assert(u.page == PIN && u.display_pin);
  pin_text("7");
  assert(!*u.pin);
  CLICK(NAV_BACK);
  read_request("cancel");
  assert(number(&p, "operation") == 7);
  assert(u.page == PIN && u.display_pin);
  event("{\"v\":1,\"gen\":1,\"event\":\"stage\",\"name\":\"cleaning_up\"}");
  assert(!u.display_pin && !u.expiry);
  puts("PASS both PIN roles and deadline");
  event("{\"v\":1,\"gen\":1,\"event\":\"session\",\"carrier\":\"tcp\"}");
  assert(u.page == SESSION);
  CLICK(PICK);
  read_request("browse");
  event("{\"v\":1,\"gen\":1,\"event\":\"files\",\"page\":0,\"more\":true}");
  event("{\"v\":1,\"gen\":1,\"event\":\"file_row\",\"row\":22,\"directory\":"
        "false,\"name\":\"demo.pdf\"}");
  swipe(BOOK_ROW, 240, 0);
  no_request();
  swipe(BOOK_ROW, -240, 0);
  read_request("browse");
  assert(number(&p, "page") == 1);
  event("{\"v\":1,\"gen\":1,\"event\":\"files\",\"page\":1,\"pages\":2,"
        "\"more\":false,\"outbox\":true,\"count\":1}");
  swipe(UP, -240, 0);
  no_request();
  swipe(UP, 240, 0);
  read_request("outbox");
  assert(number(&p, "page") == 0);
  event("{\"v\":1,\"gen\":1,\"event\":\"files\",\"page\":0,\"more\":true}");
  event("{\"v\":1,\"gen\":1,\"event\":\"file_row\",\"row\":22,\"name\":\"demo."
        "pdf\"}");
  puts("PASS swipe across files, outbox and paired devices");
  CLICK(BOOK_ROW);
  CLICK(SEND);
  read_request("toggle_book");
  assert(number(&p, "row") == 22);
  event("{\"v\":1,\"gen\":1,\"event\":\"file_offer\",\"transfer\":"
        "\"01234567890123456789012345678901\",\"name\":\"a.pdf\",\"size\":12}");
  CLICK(SERVICE_ROW + WIFI);
  read_request("services");
  assert(!strcmp(STR(&p, "service"), "wifi") && !YES(&p, "enabled") &&
         *u.ticket);
  event("{\"v\":1,\"gen\":1,\"event\":\"services\",\"wifi\":false,"
        "\"bluetooth\":true,\"export\":true}");
  CLICK(ACCEPT);
  read_request("accept");
  assert(*u.ticket && !active_transfer());
  event("{\"v\":1,\"gen\":1,\"event\":\"error\",\"message\":\"retry\"}");
  assert(*u.ticket && !active_transfer());
  CLICK(ACCEPT);
  read_request("accept");
  event("{\"v\":1,\"gen\":1,\"event\":\"file_preparing\",\"name\":\"a.pdf\","
        "\"received\":true}");
  assert(!*u.ticket);
  event("{\"v\":1,\"gen\":1,\"event\":\"file_stage\",\"stage\":\"opening_pipe\","
        "\"transfer\":\"01234567890123456789012345678901\",\"name\":\"a.pdf\"}");
  assert(active_transfer() && u.file_stage == FILE_OPENING_PIPE);
  assert(strstr(u.feedback, "正在打开传输通道"));
  event("{\"v\":1,\"gen\":1,\"event\":\"file_stage\",\"stage\":\"streaming\","
        "\"transfer\":\"01234567890123456789012345678901\",\"name\":\"a.pdf\","
        "\"bytes\":7,\"size\":12}");
  assert(u.percent == 58 && active_transfer());
  event("{\"v\":1,\"gen\":1,\"event\":\"file_progress\",\"bytes\":12,\"size\":12,"
        "\"transfer\":\"11234567890123456789012345678901\"}");
  assert(u.percent == 58);
  event("{\"v\":1,\"gen\":1,\"event\":\"file_progress\",\"bytes\":12,\"size\":12,"
        "\"transfer\":\"01234567890123456789012345678901\"}");
  assert(u.percent == 99 && u.file_stage == FILE_STREAMING && active_transfer());
  assert(strstr(u.feedback, "等待处理") && !strstr(u.feedback, "已保存"));
  event("{\"v\":1,\"gen\":1,\"event\":\"file_stage\",\"operation\":8,\"stage\":\"verifying\","
        "\"transfer\":\"01234567890123456789012345678901\",\"name\":\"a.pdf\"}");
  assert(active_transfer() && u.file_stage == FILE_VERIFYING);
  assert(strstr(u.feedback, "正在校验"));
  event("{\"v\":1,\"gen\":1,\"event\":\"file_progress\",\"bytes\":12,\"size\":"
        "12}");
  assert(strstr(u.feedback, "正在校验"));
  CLICK(CANCEL);
  read_request("cancel");
  assert(number(&p, "operation") == 8);
  assert(active_transfer() && u.file_stage == FILE_VERIFYING);
  event("{\"v\":1,\"gen\":1,\"event\":\"file_error\",\"message\":\"cancelled\"}");
  assert(!active_transfer() && u.file_stage == FILE_PREPARING);
  assert(strstr(u.feedback, "已取消"));
  puts("PASS file handles and incoming consent");
  event("{\"v\":1,\"gen\":1,\"event\":\"file_offer\",\"transfer\":"
        "\"01234567890123456789012345678901\",\"name\":\"b.pdf\",\"size\":12}");
  event("{\"v\":1,\"gen\":1,\"event\":\"error\",\"message\":\"busy\"}");
  assert(*u.ticket);
  event("{\"v\":1,\"gen\":1,\"event\":\"file_error\",\"message\":\"expired\"}");
  assert(!*u.ticket);
  puts("PASS only terminal file errors clear a pending offer");
  event("{\"v\":1,\"gen\":1,\"event\":\"file_batch_waiting\"}");
  assert(active_transfer() && strstr(u.feedback, "下一份文件"));
  event("{\"v\":1,\"gen\":1,\"event\":\"file_saved\",\"name\":\"first.pdf\",\"more\":true,\"operation\":9}");
  assert(active_transfer() && strstr(u.feedback, "下一份文件"));
  CLICK(CANCEL);
  read_request("cancel");
  assert(number(&p, "operation") == 9);
  CLICK(DISCONNECT);
  no_request();
  event("{\"v\":1,\"gen\":1,\"event\":\"file_saved\",\"name\":\"second.pdf\",\"more\":false}");
  assert(!active_transfer());
  CLICK(HISTORY_LIST);
  read_request("history");
  event("{\"v\":1,\"gen\":1,\"event\":\"history\",\"page\":0,\"more\":true}");
  event("{\"v\":1,\"gen\":1,\"event\":\"history_row\",\"name\":\"a.pdf\","
        "\"peer\":\"PC\",\"received\":true,\"size\":12,\"time\":100,\"result\":"
        "\"saved\"}");
  assert(u.page == HISTORY && u.history_n == 1 &&
         strstr(u.history_data[0].label, "a.pdf"));
  CLICK(HISTORY_ROW);
  assert(u.page == HISTORY && strstr(u.feedback, "a.pdf"));
  swipe(HISTORY_ROW, 240, 0);
  no_request();
  assert(u.tab == LOG);
  swipe(HISTORY_ROW, -240, 0);
  read_request("history");
  assert(number(&p, "page") == 1);
  CLICK(HISTORY_CLEAR);
  CLICK(HISTORY_CLEAR);
  read_request("clear_history");
  puts("PASS history page, details and clearing");
  event("{\"v\":1,\"gen\":1,\"event\":\"peers\",\"page\":0,\"more\":false}");
  event("{\"v\":1,\"gen\":1,\"event\":\"peer\",\"name\":\"PC\",\"peer\":"
        "\"0123456789012345678901234567890101234567890123456789012345678901\","
        "\"auto\":false}");
  CLICK(PEER_ROW);
  assert(u.page == PEERS && *u.peer);
  CLICK(AUTO_RECEIVE);
  read_request("auto_receive");
  assert(YES(&p, "enabled"));
  puts("PASS identity-bound automatic receipt");
  event("{\"v\":1,\"gen\":1,\"event\":\"export\",\"name\":\"test.pdf\","
        "\"pages\":30}");
  assert(u.export_pending && u.export_pages == 30 && u.page == SESSION);
  event("{\"v\":1,\"gen\":1,\"event\":\"file_preparing\",\"name\":\"other.pdf\"}");
  event("{\"v\":1,\"gen\":1,\"event\":\"file_sent\",\"name\":\"other.pdf\"}");
  assert(u.export_pending && !active_transfer() && u.export_pages == 30);
  CLICK(OPEN_PAGES);
  read_request("preview_pages");
  assert(u.page == PAGE_PICKER && number(&p, "first") == 1 && !picker.multi);
  CLICK(PAGE_OK);
  assert(u.page == PAGE_PICKER && !picker.draft.count);
  CLICK(PAGE_TILE + 1);
  CLICK(PAGE_TILE + 4);
  assert(picker.draft.count == 1 && marked(&picker.draft, 4));
  CLICK(PAGE_TILE + 4);
  assert(!picker.draft.count);
  CLICK(PAGE_TILE);
  CLICK(PAGE_MODE);
  CLICK(PAGE_TILE + 3);
  assert(picker.multi && picker.draft.count == 2);
  CLICK(PAGE_MODE);
  assert(!picker.multi && picker.draft.count == 2 && marked(&picker.draft, 0) &&
         marked(&picker.draft, 3));
  CLICK(PAGE_TILE + 2);
  assert(picker.draft.count == 1 && marked(&picker.draft, 2));
  CLICK(PAGE_ALL);
  assert(picker.multi && picker.draft.count == 30 && marked(&picker.draft, 29));
  CLICK(PAGE_TILE + 2);
  assert(picker.draft.count == 29 && !marked(&picker.draft, 2));
  CLICK(PAGE_TILE + 2);
  assert(picker.draft.count == 30);
  CLICK(PAGE_ALL);
  assert(!picker.draft.count);
  CLICK(PAGE_TILE + 1);
  swipe(PAGE_TILE, 0, 200);
  no_request();
  swipe(PAGE_TILE, 0, -200);
  read_request("preview_pages");
  assert(number(&p, "first") == 10 && picker.draft.count == 1);
  event("{\"v\":1,\"gen\":1,\"event\":\"page_preview\",\"serial\":1,\"token\":\"\"}");
  assert(picker.loading);
  event("{\"v\":1,\"gen\":1,\"event\":\"page_preview\",\"serial\":2,\"token\":\"\"}");
  assert(!picker.loading);
  CLICK(PAGE_TILE + 2);
  CLICK(PAGE_TILE + 1);
  CLICK(PAGE_TILE + 2);
  swipe(PAGE_TILE, 0, -200);
  read_request("preview_pages");
  assert(number(&p, "first") == 19);
  swipe(PAGE_TILE, 0, 200);
  read_request("preview_pages");
  assert(number(&p, "first") == 10 && picker.draft.count == 2);
  swipe(PAGE_TILE, -200, 0);
  read_request("preview_pages");
  swipe(PAGE_TILE, 0, -200);
  read_request("preview_pages");
  assert(number(&p, "first") == 28 && picker.draft.count == 2);
  swipe(PAGE_TILE, 0, -200);
  no_request();
  CLICK(PAGE_TILE + 3);
  assert(picker.draft.count == 2);
  CLICK(PAGE_TILE + 2);
  CLICK(PAGE_OK);
  read_request("preview_pages");
  assert(number(&p, "first") == 0 && u.page == SESSION && picker.saved.count == 3);
  no_request();
  CLICK(OPEN_PAGES);
  read_request("preview_pages");
  assert(picker.multi && picker.draft.count == 3);
  CLICK(PAGE_TILE + 1);
  CLICK(PAGE_BACK);
  read_request("preview_pages");
  assert(picker.saved.count == 3);
  CLICK(PICK);
  read_request("send_export");
  assert(!strcmp(STR(&p, "pages"), "20400002"));
  puts("PASS explicit confirmation, single/multiple selection, drag suppression, stale previews and cross-screen export");
  event("{\"v\":1,\"gen\":1,\"event\":\"export\",\"name\":\"test.pdf\",\"pages\":30}");
  assert(!picker.saved.count);
  CLICK(OPEN_PAGES);
  read_request("preview_pages");
  CLICK(PAGE_ALL);
  CLICK(PAGE_OK);
  read_request("preview_pages");
  CLICK(OPEN_PAGES);
  read_request("preview_pages");
  assert(picker.draft.count == 30 && picker.multi);
  CLICK(PAGE_BACK);
  read_request("preview_pages");
  CLICK(PICK);
  read_request("send_export");
  assert(!*STR(&p, "pages"));
  event("{\"v\":1,\"gen\":1,\"event\":\"export_warning\",\"operation\":31,\"pages\":\"12\","
        "\"unlocated\":1}");
  assert(u.page == EXPORT_CONFIRM && u.warn_total == 1);
  assert(strstr(u.warnings[0], "12") && strstr(u.warnings[0], "1 处"));
  warnings("101, 103, 105, 107, 109, 111, 113, 115, 117, 119, 121, 123, 125, "
           "127, 129, 131, 133, 135, 137, 139, 141, 143, 145, 147, 149, 151",
           2);
  assert(u.warn_total == 2 && !u.warn_page);
  swipe(EXPORT_ALLOW, 240, 0);
  assert(!u.warn_page);
  swipe(EXPORT_REJECT, -240, 0);
  swipe(EXPORT_ALLOW, -240, 0);
  no_request();
  assert(u.warn_page == 1 && strstr(u.warnings[1], "151") &&
         strstr(u.warnings[1], "2 处"));
  swipe(EXPORT_ALLOW, 240, 0);
  assert(u.warn_page == 0);
  puts("PASS multiple damaged pages and page navigation");
  CLICK(EXPORT_ALLOW);
  read_request("confirm_export");
  assert(YES(&p, "allow") && number(&p, "operation") == 31);
  event("{\"v\":1,\"gen\":1,\"event\":\"session\"}");
  event("{\"v\":1,\"gen\":1,\"event\":\"export_queued\",\"name\":\"test.pdf\"}");
  event("{\"v\":1,\"gen\":1,\"event\":\"file_sent\",\"name\":\"test.pdf\"}");
  assert(!u.export_pending);
  puts("PASS entire document export and damaged page decision");
  event("{\"v\":1,\"gen\":1,\"event\":\"export\",\"name\":\"Book\",\"pages\":0,"
        "\"mode\":\"book\"}");
  assert(u.export_pending && u.export_book);
  CLICK(OPEN_PAGES);
  no_request();
  CLICK(EXPORT_SUMMARY);
  read_request("send_export");
  assert(!strcmp(STR(&p, "mode"), "summary"));
  event("{\"v\":1,\"gen\":1,\"event\":\"export_error\",\"message\":\"expired\","
        "\"reset\":true}");
  assert(!u.export_pending && !u.export_book && !active_transfer());
  event("{\"v\":1,\"gen\":1,\"event\":\"export\",\"name\":\"Book\",\"pages\":0,"
        "\"mode\":\"book\"}");
  CLICK(PICK);
  read_request("send_export");
  assert(!strcmp(STR(&p, "mode"), "book"));
  puts("PASS whole-flowing-book and annotation-summary export selection/reset");

  event("{\"v\":1,\"gen\":1,\"event\":\"export_queued\"}");
  assert(!u.export_pending && !u.export_book && active_transfer());
  event(
      "{\"v\":1,\"gen\":1,\"event\":\"file_error\",\"message\":\"rejected\"}");
  assert(!u.export_pending && !active_transfer());
  puts("PASS rejected PDF cannot leave a stale selection");

  event("{\"v\":1,\"gen\":1,\"event\":\"export\",\"name\":\"notes.pdf\","
        "\"pages\":15}");
  CLICK(CHANGE_TARGET);
  read_request("disconnect");
  event("{\"v\":1,\"gen\":1,\"event\":\"idle\"}");
  no_request();
  assert(u.page == DISCOVER && u.export_pending);
  event("{\"v\":1,\"gen\":2,\"event\":\"session\",\"name\":\"Android\"}");
  assert(u.page == SESSION && !strcmp(u.connected_name, "Android") &&
         u.export_pending);
  CLICK(PICK);
  read_request("send_export");
  event("{\"v\":1,\"gen\":2,\"event\":\"export_warning\",\"operation\":32,\"pages\":\"2\"}");
  CLICK(EXPORT_REJECT);
  read_request("confirm_export");
  assert(!YES(&p, "allow") && number(&p, "operation") == 32);
  puts("PASS change recipient and cancel damaged export");
  Packet bad;
  strcpy(bad.data, "{\"v\":1,\"v\":2}");
  assert(!parse(&bad, strlen(bad.data)));
  char big[LIMIT + 2] = {0};
  assert(send(mock, big, sizeof(big), 0) == sizeof(big));
  assert(receive_packet(&p) == -1);
  puts("PASS duplicate and oversized packets");
  CLICK(EXIT);
  assert(u.done && recv(mock, p.data, LIMIT, MSG_DONTWAIT) < 0 &&
         errno == EAGAIN);
  close(channel);
  close(mock);
  puts("PASS UI closes independently");
  return 0;
}
