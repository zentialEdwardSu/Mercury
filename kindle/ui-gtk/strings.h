// The agent reports stable error codes. GTK alone chooses the display language.
#pragma once

#define MERCURY_TEXT(X) \
  X(action_failed, "Request failed. Retry or exit.", "操作未发送，请重试或退出") \
  X(keyboard_failed, "Keyboard unavailable. Tap the field to retry.", "无法打开系统键盘，请轻点输入框重试") \
  X(pair_device, "Pair device", "配对设备") \
  X(device_name, "Device name", "本机名称") \
  X(choose_files, "Choose files", "选择文件") \
  X(paired, "Paired", "已配对设备") \
  X(history, "History", "传输历史") \
  X(choose_pages, "Select pages", "选择页面") \
  X(outbox, "Outbox", "待发文件") \
  X(connected, "Connected", "已连接") \
  X(direct, "Direct", "可直连") \
  X(request_connect, "Connection request", "请求连接") \
  X(online, "Online", "在线") \
  X(not_scanned, "Not scanned", "未查找") \
  X(searching, "Searching", "查找中") \
  X(not_found, "Not found", "未发现") \
  X(page, "Page %u", "第 %u 页") \
  X(send_to, "Send to", "发送至") \
  X(pair_new, "Pair new device", "配对新设备") \
  X(direct_devices, "Nearby devices · Wi-Fi Direct", "附近设备 · 无线直连") \
  X(nearby, "Nearby devices", "附近设备") \
  X(scan, "Looking for devices…", "正在查找设备…") \
  X(outbox_count, "Outbox (%llu)", "待发文件 (%llu)") \
  X(done, "Done", "完成") \
  X(send, "Send", "发送") \
  X(add_files, "Add files", "添加文件") \
  X(up, "Up", "上一级") \
  X(receive_files, "Receive files", "接收文件") \
  X(transfers, "Transfer", "文件传输") \
  X(share, "Share", "分享") \
  X(cancel_transfer, "Cancel transfer", "取消传输") \
  X(cancel_export, "Cancel export", "取消本次导出") \
  X(processing, "Transfer complete. Processing…", "数据已传输，等待处理…") \
  X(progress, "Transferring · %u%% · %llu / %llu KiB", "正在传输 · %u%% · %llu / %llu KiB") \
  X(sent, "Sent", "已发送") \
  X(deleted, "Deleted", "已删除") \
  X(saved, "Saved", "已保存") \
  X(failed, "Failed", "失败") \
  X(rejected, "Declined", "已拒绝") \
  X(cancelled, "Cancelled", "已取消") \
  X(uncertain, "Unconfirmed", "待核实") \
  X(incomplete, "Incomplete", "未完成") \
  X(busy, "Another task is in progress", "正在处理另一项任务") \
  X(too_large, "File exceeds 1 GiB", "文件超过 1 GiB") \
  X(unsupported, "Unsupported file type", "文件格式不支持") \
  X(timeout, "Operation timed out", "操作超时") \
  X(checksum, "File verification failed", "文件校验失败") \
  X(space, "Not enough storage", "存储空间不足") \
  X(outcome_unknown, "Save could not be confirmed", "保存结果待核实") \
  X(teardown, "File saved. Connection failed to close.", "文件已保存，连接关闭异常") \
  X(authentication, "Authentication failed", "身份验证失败") \
  X(unsafe_name, "Unsupported file name", "文件名不支持") \
  X(missing, "Source file not found", "来源文件不存在") \
  X(conflict, "Conflicting file requests", "文件请求冲突") \
  X(io, "File read or write failed", "文件读写失败") \
  X(retry, "Operation failed. Try again.", "操作未完成，请重试") \
  X(pen_pages, "Missing strokes on pages %s", "第 %s 页有笔迹无法导出") \
  X(pen_header, "Missing strokes on these pages", "以下页面有笔迹无法导出") \
  X(missing_notes, "%s%llu annotations could not be located", "%s%llu 处标注无法定位") \
  X(missing_strokes, "Some annotations were omitted from the PDF", "部分标注未能写入 PDF") \
  X(history_info, "%s    ·    %llu bytes    ·    %.255s", "%s    ·    %llu 字节    ·    %.255s") \
  X(history_empty, "No transfers yet", "暂无传输记录") \
  X(history_unavailable, "History unavailable", "传输记录暂不可用") \
  X(overlay_on, "Share button ✓", "悬浮按钮 ✓") \
  X(overlay, "Share button", "悬浮按钮") \
  X(radio_busy, "Radio resources are still in use", "无线资源未释放") \
  X(no_devices, "No devices found", "未发现设备") \
  X(bluetooth_scan, "Looking for devices over Bluetooth…", "正在通过蓝牙查找设备…") \
  X(disconnecting, "Disconnecting…", "正在断开…") \
  X(connecting, "Connecting…", "连接中…") \
  X(verifying, "Verifying…", "正在验证…") \
  X(lan_only, " · LAN only", " · 仅局域网") \
  X(display_pin, "Enter this code on the other device", "在另一台设备上输入配对码") \
  X(enter_pin, "Enter the six-digit code from the other device", "输入对方显示的六位码") \
  X(cancel_connection, "Cancelling connection…", "正在取消连接…") \
  X(waiting_forget, "Waiting for the device to confirm unpairing…", "正在等待对方确认解除配对…") \
  X(verify_pair, "Verifying device. Check that the other device is still paired.", "正在验证已配对设备，请确认对方仍保留配对") \
  X(connection_start, "Connecting…", "正在连接…") \
  X(waiting_approval, "Waiting for acceptance", "等待对方接收") \
  X(waiting_next, "Waiting for the next file…", "等待下一份文件…") \
  X(rejecting, "Declining…", "正在拒绝接收…") \
  X(preparing_receive, "Preparing to receive…", "正在准备接收…") \
  X(preparing_send, "Preparing files…", "正在准备文件…") \
  X(one_file, "%llu file", "%llu 个文件") \
  X(batch, "%llu files", "%llu 个文件") \
  X(file_size, "%.255s\n%llu bytes", "%.255s\n%llu 字节") \
  X(saving, "Verifying and saving…", "正在校验并保存…") \
  X(waiting_save, "Waiting for save confirmation…", "等待对方确认保存…") \
  X(opening_pipe, "Opening transfer channel…", "正在打开传输通道…") \
  X(streaming, "Transferring…", "正在传输…") \
  X(peer_saved, "Saved by recipient", "对方已保存") \
  X(saved_next, "%s · Saved. Waiting for next file…", "%s · 已保存，等待下一份文件…") \
  X(invalid, "Missing · ", "失效 · ") \
  X(forgotten, "Device unpaired", "已解除配对") \
  X(device, "Device", "设备") \
  X(inbox, "Received", "已收文件") \
  X(inbox_empty, "No received files", "暂无已收文件") \
  X(delete_file, "Delete", "删除文件") \
  X(waiting, "Waiting for recipient", "等待接收") \
  X(pdf_connect, "PDF ready. Connecting…", "PDF 已就绪，正在连接…") \
  X(preparing_pdf, "Preparing PDF…", "正在准备 PDF…") \
  X(name_size, "%zu / %d UTF-8 bytes", "%zu / %d UTF-8 字节") \
  X(invalid_input, "Enter a shorter, non-empty name", "内容为空或过长") \
  X(forget, "Forget", "忘记设备") \
  X(disable_confirm, "Tap Note export again to cancel the export and disable it", "再次点击笔记导出，将取消当前导出并关闭服务") \
  X(retry_now, "Retry now", "立即重试") \
  X(forget_pending, "Transfers paused until the other device confirms unpairing", "等待对方确认解除配对，期间暂停收发文件") \
  X(auto_on, "Auto-accept ✓", "自动接收 ✓") \
  X(auto, "Auto-accept", "自动接收") \
  X(cancel_request, "Cancellation requested…", "已请求取消…") \
  X(finish_task, "Finish the current task first", "请先结束当前任务") \
  X(transferring, "Transferring", "传输中") \
  X(confirm_forget, "Confirm", "确认忘记") \
  X(forget_hint, "Both devices will unpair after the other device confirms", "对方确认收到后，双方将解除配对") \
  X(confirm_delete, "Confirm", "确认删除") \
  X(delete_prompt, "Delete %s?", "删除 %s？") \
  X(clear_prompt, "Tap again to clear history", "再次点击清空历史") \
  X(no_bluetooth, "Scanning Bluetooth. No devices yet.", "蓝牙扫描中，暂未发现设备") \
  X(pin_expired, "Pairing code expired", "验证码已超时") \
  X(recent, "Recent transfers", "最近传输") \
  X(all, "All", "全部") \
  X(wifi, "Wi-Fi standby", "Wi-Fi 待命") \
  X(bluetooth, "BT standby", "蓝牙待命") \
  X(export, "Note export", "笔记导出") \
  X(back, "Back", "返回") \
  X(close, "Close", "关闭") \
  X(refresh, "Scan", "刷新") \
  X(cancel, "Cancel", "取消") \
  X(confirm, "Confirm", "确认") \
  X(switch_device, "Switch device", "切换设备") \
  X(reject, "Decline", "拒绝") \
  X(receive, "Accept", "接收") \
  X(summary, "Annotations", "标注汇总") \
  X(cancel_task, "Cancel task", "取消任务") \
  X(save, "Save", "保存") \
  X(files_empty, "No supported files in this folder", "此文件夹中没有可发送的文档") \
  X(paired_empty, "No paired devices", "暂无已配对设备") \
  X(connect, "Connect", "连接设备") \
  X(clear, "Clear", "清空") \
  X(warning, "Some annotations could not be exported", "部分标注无法导出") \
  X(warning_detail, "The PDF will be sent without these annotations.", "继续发送的 PDF 将缺少这些标注。") \
  X(send_anyway, "Send anyway", "仍然发送") \
  X(unpairing, "Unpairing", "待解除配对") \
  X(unavailable, "Unavailable", "不可用") \
  X(pair_request, "Pairing request", "请求配对") \
  X(pair, "Pair", "配对") \
  X(ask_first, "Ask first", "接收前询问") \
  X(remove, "Remove", "移除") \
  X(updating, "Updating", "更新中") \
  X(exporting, "Exporting", "导出中") \
  X(enabled, "Enabled", "已启用") \
  X(disabled, "Off", "已关闭") \
  X(scanning, "Searching", "前台查找中") \
  X(paused, "Not searching", "未在查找") \
  X(online_count, "%u online", "%u 台在线") \
  X(linking, "Connecting", "连接中") \
  X(looking, "Searching", "正在查找") \
  X(standby, "Standby", "待命") \
  X(free_gib, "%.1f GiB free", "可用 %.1f GiB") \
  X(free_mib, "%llu MiB free", "可用 %llu MiB") \
  X(send_selected, "Send %u pages", "发送所选 %u 页") \
  X(page_list, "Pages %s", "第 %s 页") \
  X(selected_of, "Selected %u / %llu", "已选 %u / %llu 页") \
  X(send_all, "Send all %llu pages", "发送全部 %llu 页") \
  X(all_pages, "All %llu pages", "全部 %llu 页") \
  X(book, "Annotated book", "整本带标注") \
  X(selected_count, "Selected %u", "已选 %u 页") \
  X(deselect, "Clear all", "取消全选") \
  X(select_all, "Select all", "全选") \
  X(page_position, "%u / %llu", "%u / %llu 页") \
  X(page_span, "%u–%u / %llu", "%u–%u / %llu 页") \
  X(loading, "Loading…", "加载中…") \
  X(no_preview, "No preview", "暂无预览") \
  X(select, "Select", "选择") \
  X(ok, "OK", "确定") \
  X(check_network, "Check that Wi-Fi has recovered", "请检查无线网络是否恢复") \
  X(export_interrupted, "Export interrupted", "导出中断") \
  X(permissions, "Check pairing and wireless permissions", "请检查设备配对和无线权限") \
  X(network, "Network unavailable", "网络不可用") \
  X(reselect, "Refresh and select again", "请刷新后重新选择") \
  X(check_input, "Check your input", "请检查输入") \
  X(unsupported_action, "This device does not support this action", "设备暂不支持此操作") \
  X(history_failed, "File deleted but history could not be updated", "文件已删除，历史记录未更新") \
  X(delete_failed, "File changed or cannot be deleted. Select it again.", "文件已变更或不可删除，请重新选择") \
  X(invalid_selection, "Choose up to 64 non-empty files", "请选择非空文件，每次最多 64 个") \
  X(pdf_radio, "PDF ready. Could not release the connection.", "PDF 已生成，无线连接未能释放") \
  X(pdf_unpaired, "Device unpaired. PDF not sent.", "已解除配对，未发送 PDF") \
  X(pdf_connect_failed, "PDF ready. Connection failed. Share again.", "PDF 已生成，连接失败，请重新分享") \
  X(unpair_failed, "Unpairing unconfirmed. Check both app versions and connections.", "解除配对尚未确认，请检查双方版本和连接") \
  X(pair_failed, "Check the network and pairing on both devices", "未能验证已配对设备，请检查网络和双方的配对记录") \
  X(pdf_lost, "PDF ready. Connection lost. Share again.", "PDF 已生成，连接中断，请重新分享") \
  X(outbox_failed, "Could not update the outbox", "待发列表未能更新") \
  X(send_cancelled, "Sending cancelled", "已取消发送") \
  X(source_mismatch, "Could not match notes to the source document", "无法核对原文和笔迹") \
  X(no_annotations, "No handwritten annotations on this device", "未找到本机手写批注") \
  X(saving_annotations, "Wait for annotations to finish saving", "请等待批注保存完成") \
  X(annotation_position, "Could not locate annotations", "无法核对批注位置") \
  X(share_failed, "Could not read sharing request", "无法读取分享请求") \
  X(reopen_share, "Reopen the share panel", "请重新打开分享面板") \
  X(page_mismatch, "Page count changed. Save and try again.", "页数不一致，请保存后重试") \
  X(page_order, "Source pages are missing", "原文页序不完整") \
  X(multiple_sources, "Multiple source documents found", "原文不唯一") \
  X(export_cancelled, "Export cancelled", "导出已取消") \
  X(export_tool, "Export tool unavailable", "导出工具不可用") \
  X(export_timeout, "Export timed out", "导出超时") \
  X(conversion, "Conversion failed", "转换失败") \
  X(saving_note, "Wait for the note to finish saving", "请等待笔记保存完成") \
  X(kindle_space, "Not enough space on Kindle", "Kindle 空间不足") \
  X(protected, "Cannot read protected content", "无法读取受保护的内容") \
  X(incomplete_export, "Could not export the entire document", "无法完整导出文档") \
  X(index_failed, "Could not stage the index", "索引暂存失败") \
  X(preview_failed, "Preview unavailable", "预览不可用") \
  X(reselect_pages, "Select pages again", "请重新选择页面") \
  X(changed_note, "Note changed. Share again.", "笔记已更改，请重新分享") \
  X(create_directory, "Could not create export folder", "无法建立导出目录") \
  X(export_directory, "Export folder unavailable", "导出目录不可用") \
  X(reselect_export, "Choose an export method again", "请重新选择导出方式") \
  X(pdf_verification, "Could not verify the PDF", "无法核对 PDF") \
  X(pages_changed, "Page count changed. Sending cancelled.", "页数不一致，已取消发送") \
  X(pdf_read, "Could not read the PDF", "无法读取 PDF") \
  X(pdf_large, "PDF exceeds 1 GiB", "PDF 超过 1 GiB") \
  X(pdf_empty, "Empty PDF", "PDF 为空") \
  X(pdf_corrupt, "Too many damaged pages. Sending cancelled.", "受损页数过多，已取消发送") \
  X(overlay_read, "Could not read share button settings", "无法读取悬浮按钮设置") \
  X(overlay_start, "Could not start share button", "悬浮按钮启动失败") \
  X(overlay_write, "Could not save share button settings", "无法保存悬浮按钮设置") \
  X(overlay_stopped, "Share button stopped", "悬浮按钮已停止") \
  X(export_off, "Note export disabled", "导出已关闭") \
  X(read_failed, "Could not read the document", "读取失败") \
  X(release_failed, "Could not release the connection. Share again.", "无线连接未能释放，请重新分享") \
  X(paired_expired, "Pairing expired. Pair again.", "配对已失效，请重新配对") \
  X(pdf_target, "PDF ready. Recipient not found. Share again.", "PDF 已生成，未找到接收设备，请重新分享") \
  X(target_connection, "Could not connect to the recipient. Share again.", "无法连接接收设备，请重新分享") \
  X(changed_source, "Document or device changed. Share again.", "文档或设备已变化，请重新分享") \
  X(pdf_send, "Could not send the PDF. Share again.", "无法发送 PDF，请重新分享") \
  X(settings, "Settings", "设置") \
  X(language, "Language", "语言") \
  X(system, "System", "跟随系统") \
  X(english, "English", "English") \
  X(chinese, "简体中文", "简体中文") \
  X(check_update, "Check for updates", "检查更新") \
  X(checking, "Checking for updates…", "正在检查更新…") \
  X(up_to_date, "Mercury is up to date", "已是最新版本") \
  X(available, "Mercury %s is available", "可更新至 Mercury %s") \
  X(install, "Install and restart", "安装并重启") \
  X(installing, "Checking package and installing…", "正在检查并安装更新…") \
  X(dev_updates, "Updates are disabled in Mercury Dev.", "Mercury Dev 已禁用正式版更新") \
  X(update_failed, "Update failed. Check Wi-Fi and try again.", "更新失败，请检查无线网络后重试") \
  X(update_busy, "Disconnect and finish transfers or exports first.", "请先断开连接并完成传输和导出") \
  X(update_source, "Check the Mercury KPM source.\nSee the installation guide.", "请检查 Mercury 软件源，详见安装指南") \
  X(update_kpm, "Requires KPM 0.2.4 for Kindle HF.", "需要安装 Kindle HF 版 KPM 0.2.4") \
  X(update_invalid, "Update could not be verified.", "更新校验失败") \
  X(update_recovery, "Installation failed. Retry from Settings.", "安装失败，请在设置中重试") \
  X(next, "Next", "下一页") \
  X(prev, "Previous", "上一页") \
  X(select_again, "Select %s again", "请重新选择 %s") \
  X(notes, "Release notes (English)", "更新说明（英文）") \
  X(restart_hint, "Mercury will close during installation.", "安装期间 Mercury 将关闭。")

#define TEXT_ENUM(key, en, zh) TXT_##key,
enum text_id { TXT_empty, MERCURY_TEXT(TEXT_ENUM) TXT_COUNT };
#undef TEXT_ENUM

#define TEXT_PAIR(key, en, zh) [TXT_##key] = {#key, en, zh},
static const struct {
  const char *code, *english, *chinese;
} catalog[TXT_COUNT] = {
    [TXT_empty] = {"", "", ""},
    MERCURY_TEXT(TEXT_PAIR)
};
#undef TEXT_PAIR
#undef MERCURY_TEXT

static bool chinese;
static const char *translated(enum text_id id) {
  return chinese ? catalog[id].chinese : catalog[id].english;
}
#define T(key) translated(TXT_##key)
