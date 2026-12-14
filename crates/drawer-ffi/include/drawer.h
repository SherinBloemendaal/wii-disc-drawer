/*
 * C interface of Wii Disc Drawer (crates/drawer-ffi), used by the Mac app.
 *
 * One method of the core per call: the method is a name such as "drive.scan", the request and
 * the answer are JSON. The answer is {"ok": ...} or {"error": {"kind": ..., "message": ...}}.
 * crates/drawer-ffi/src/api.rs lists every method with its request and answer.
 */

#ifndef DRAWER_H
#define DRAWER_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * Progress of a long task: the work done and the total. Return false to stop; the task then
 * removes what it wrote and answers with the error kind "cancelled". Called on the thread that
 * called drawer_call.
 */
typedef bool (*DrawerProgress)(void *context, uint64_t done, uint64_t total);

/*
 * Runs `method` with the JSON `request` and returns the JSON answer. Blocks until the method is
 * done, so call it off the main thread. `context` is passed to `progress` as it is; `progress`
 * may be NULL. Free the answer with drawer_free.
 */
char *drawer_call(const char *method, const char *request, DrawerProgress progress, void *context);

/* Frees an answer of drawer_call. NULL is ignored. */
void drawer_free(char *answer);

#ifdef __cplusplus
}
#endif

#endif /* DRAWER_H */
