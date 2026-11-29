#ifndef AIRCLIP_H
#define AIRCLIP_H

// One client. Safe to call from any thread; calls block, so keep them off the main thread.
typedef struct AirClip AirClip;

// Release with airclip_free.
AirClip *airclip_new(void);

// Takes a JSON request and returns {"ok": ...} or {"error": {...}}. See src/lib.rs for the
// requests. Release the reply with airclip_free_string.
char *airclip_call(const AirClip *client, const char *request);

void airclip_free_string(char *reply);

// Stops sync and releases the client. No call may be running or follow.
void airclip_free(AirClip *client);

#endif
