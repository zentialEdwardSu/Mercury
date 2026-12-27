package io.peerconnection.mercury

import android.content.Context
import android.content.SharedPreferences
import app.tauri.plugin.JSObject

// Native storage is also available to the service and share sheet before Tauri starts.
internal val Context.languageSettings: SharedPreferences
    get() = getSharedPreferences("mercury-language", Context.MODE_PRIVATE)

private val Context.chinese: Boolean
    get() = when (languageSettings.getString("language", "system")) {
        "zh-CN" -> true
        "en" -> false
        else -> resources.configuration.locales[0].language == "zh"
    }

internal fun Context.uiText(english: String, simplifiedChinese: String): String =
    if (chinese) simplifiedChinese else english

internal fun Context.resolveLanguage(data: JSObject): JSObject {
    if (!data.isNull("preference")) {
        val selection = data.getString("preference")
        require(selection in setOf("system", "en", "zh-CN"))
        check(languageSettings.edit().putString("language", selection).commit())
    }
    return JSObject()
        .put("preference", languageSettings.getString("language", "system"))
        .put("language", if (chinese) "zh-CN" else "en")
}
