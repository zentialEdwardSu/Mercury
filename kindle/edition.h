// Keep KPM, GTK and the share handoff on the same private installation.
#pragma once
#ifdef MERCURY_DISTRIBUTION
#define OFFICIAL_BUILD 1
#define APP_PACKAGE "mercury"
#define APP_NAME "Mercury"
#define APP_ID "io.peerconnection.mercury"
#else
#define OFFICIAL_BUILD 0
#define APP_PACKAGE "mercury-dev"
#define APP_NAME "Mercury Dev"
#define APP_ID "io.peerconnection.mercury.dev"
#endif
#define APP_STATE "/pdata/" APP_PACKAGE
