// Compile separately for tests. No GTK window or connection to the running service.
#define main mercury_ui_main
#include "main.c"
#undef main
#undef NDEBUG
#include <assert.h>

static int peer_fd;
static void expect_empty(void) {
  char b;
  assert(recv(peer_fd, &b, 1, MSG_DONTWAIT) < 0 && errno == EAGAIN);
}

static void deliver(const char *json) {
  Packet packet = {0};
  snprintf(packet.data, sizeof(packet.data), "%s", json);
  assert(parse(&packet, strlen(json)));
  incoming(&packet);
}

int main(void) {
  int pair[2];
  assert(socketpair(AF_UNIX, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, pair) == 0);
  channel = pair[0];
  peer_fd = pair[1];
  deliver("{\"event\":\"hello\",\"version\":\"0.0.1-dev\",\"locale\":\"zh-CN\"}");
  assert(!OFFICIAL_BUILD && chinese && !strcmp(u.version, "Mercury Dev 0.0.1-dev"));
  CLICK(TAB_ROW + PREFERENCES);
  CLICK(CHECK_UPDATE);
  assert(u.update_message == TXT_dev_updates);
  CLICK(INSTALL_UPDATE);
  expect_empty();
  u.page = HISTORY;
  u.inbox = true;
  u.history_n = 2;
  u.history_data[0].id = 1;
  u.history_data[1].id = 2;
  strcpy(u.history_data[0].label, "test.txt");
  strcpy(u.history_data[1].label, "other.txt");

  action(NULL, (void *)(intptr_t)HISTORY_DELETE);
  expect_empty();
  action(NULL, (void *)(intptr_t)HISTORY_ROW);
  action(NULL, (void *)(intptr_t)HISTORY_DELETE);
  assert(strstr(u.feedback, "test.txt"));
  expect_empty();
  // A new selection must disarm the previous confirmation.
  action(NULL, (void *)(intptr_t)(HISTORY_ROW + 1));
  action(NULL, (void *)(intptr_t)HISTORY_DELETE);
  assert(strstr(u.feedback, "other.txt"));
  expect_empty();
  action(NULL, (void *)(intptr_t)HISTORY_ROW);
  action(NULL, (void *)(intptr_t)HISTORY_DELETE);
  u.confirm_delete_until = now() - 1;
  action(NULL, (void *)(intptr_t)HISTORY_DELETE);
  expect_empty();
  action(NULL, (void *)(intptr_t)HISTORY_DELETE);
  char buf[256] = {0};
  ssize_t n = recv(peer_fd, buf, sizeof(buf) - 1, MSG_DONTWAIT);
  assert(n > 0 && strstr(buf, "\"op\":\"delete_inbox\",\"row\":1,\"page\":0"));
  puts(buf);
  action(NULL, (void *)(intptr_t)HISTORY_DELETE);
  expect_empty();
  // Forget is a distinct, expiring action and never fires when the user
  // switches to the neighboring auto-receive control.
  u.page = PEERS;
  strcpy(u.peer, "fixture");
  u.peers_n = 1;
  strcpy(u.peers[0].peer, "fixture");
  action(NULL, (void *)(intptr_t)FORGET);
  expect_empty();
  u.confirm_forget_until = now() - 1;
  action(NULL, (void *)(intptr_t)FORGET);
  expect_empty();
  action(NULL, (void *)(intptr_t)AUTO_RECEIVE);
  memset(buf, 0, sizeof buf);
  n = recv(peer_fd, buf, sizeof(buf) - 1, MSG_DONTWAIT);
  assert(n > 0 && strstr(buf, "\"op\":\"auto_receive\"") && !u.forget);
  expect_empty();
  // A scan rotation must not dismiss conversion or give consent to a warning.
  u.page = DISCOVER;
  deliver("{\"event\":\"export\",\"name\":\"test.pdf\",\"pages\":2}");
  deliver("{\"event\":\"export_target\",\"peer\":\"abc\",\"name\":\"test-pc\"}");
  assert(u.page == SESSION && !u.connected && u.export_pending);
  CLICK(PICK);
  memset(buf, 0, sizeof buf);
  assert(recv(peer_fd, buf, sizeof buf - 1, MSG_DONTWAIT) > 0);
  assert(strstr(buf, "\"op\":\"send_export\""));
  deliver("{\"event\":\"exporting\",\"name\":\"test.pdf\"}");
  deliver("{\"event\":\"scanning\",\"gen\":1}");
  assert(u.page == SESSION && !u.connected && u.exporting && active_transfer());
  assert(strstr(u.feedback, "准备 PDF"));
  deliver("{\"event\":\"export_warning\",\"gen\":1,\"operation\":19,\"pages\":\"2\"}");
  deliver("{\"event\":\"scanning\",\"gen\":2}");
  assert(u.page == EXPORT_CONFIRM);
  expect_empty();
  CLICK(EXPORT_ALLOW);
  memset(buf, 0, sizeof buf);
  assert(recv(peer_fd, buf, sizeof buf - 1, MSG_DONTWAIT) > 0);
  assert(strstr(buf, "\"op\":\"confirm_export\"") && strstr(buf, "\"allow\":true") &&
         strstr(buf, "\"operation\":19"));
  deliver("{\"event\":\"exporting\",\"gen\":2,\"connecting\":true}");
  assert(!u.connected && strstr(u.feedback, "正在连接"));
  deliver("{\"event\":\"session\",\"gen\":2,\"peer\":\"abc\",\"name\":\"test-pc\"}");
  deliver("{\"event\":\"export_queued\",\"gen\":2}");
  assert(u.connected && active_transfer() && !u.exporting && !u.export_pending);
  deliver("{\"event\":\"file_stage\",\"gen\":2,\"stage\":\"awaiting_receipt\","
          "\"transfer\":\"01234567890123456789012345678901\",\"name\":\"test.pdf\"}");
  assert(active_transfer() && u.file_stage == FILE_AWAITING_RECEIPT);
  assert(strstr(u.feedback, "等待对方确认保存"));
  deliver("{\"event\":\"file_progress\",\"gen\":2,\"bytes\":42,\"size\":42}");
  assert(u.file_stage == FILE_AWAITING_RECEIPT);
  assert(strstr(u.feedback, "等待对方确认保存"));
  deliver("{\"event\":\"file_sent\",\"gen\":2,\"name\":\"test.pdf\"}");
  assert(!active_transfer() && u.file_stage == FILE_PREPARING);
  assert(strstr(u.feedback, "对方已保存"));
  // On reattach the first transfer update can be the current lifecycle stage.
  deliver("{\"event\":\"session\",\"gen\":3,\"peer\":\"abc\",\"name\":\"test-pc\"}");
  deliver("{\"event\":\"file_stage\",\"gen\":3,\"stage\":\"awaiting_receipt\","
          "\"transfer\":\"01234567890123456789012345678901\",\"name\":\"test.pdf\"}");
  assert(active_transfer() && u.file_stage == FILE_AWAITING_RECEIPT);
  deliver("{\"event\":\"file_error\",\"gen\":3,\"message\":\"outcome_unknown\"}");
  assert(!active_transfer() && u.file_stage == FILE_PREPARING);
  assert(strstr(u.feedback, "保存结果待核实"));
  deliver("{\"event\":\"idle\",\"gen\":3}");
  deliver("{\"event\":\"scanning\",\"gen\":4,\"ble_only\":true}");
  deliver("{\"event\":\"candidate\",\"gen\":4,\"row\":5,\"name\":\"pc\","
          "\"peer\":\"fixture\",\"paired\":true,\"enabled\":false,\"direct\":false}");
  assert(u.scanning && u.ble_only && u.visible_n == 1 && !online_row("fixture"));
  assert(u.nearby[0].lan_only);
  deliver("{\"event\":\"candidate\",\"gen\":4,\"row\":5,\"name\":\"pc\","
          "\"peer\":\"fixture\",\"paired\":true,\"enabled\":true,\"direct\":true}");
  assert(u.visible_n == 1 && !strcmp(presence("fixture"), "可直连"));
  assert(!strcmp(u.nearby[0].label, "pc"));
  deliver("{\"event\":\"scanning\",\"gen\":5,\"ble_only\":false}");
  deliver("{\"event\":\"candidate\",\"gen\":4,\"row\":5,\"name\":\"stale\",\"enabled\":true}");
  assert(u.scanning && !u.ble_only && !u.visible_n && !online_row("fixture"));
  deliver("{\"event\":\"candidate\",\"gen\":5,\"row\":6,\"name\":\"pc\","
          "\"peer\":\"fixture\",\"paired\":true,\"enabled\":true}");
  assert(!strcmp(presence("fixture"), "在线"));
  expect_empty();
  close(peer_fd);
  close(channel);
  return 0;
}
