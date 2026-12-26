/*
 * tern_plugin.h: the C interface of Terminal Engine native plugins, version 1.
 *
 * A plugin is a shared library (.so, .dll, .dylib) in the plugins/ folder of a project. A Tern
 * script loads it with te_tern.load_plugin("name") and calls its functions. The rules of when a
 * plugin may be loaded, and these of the interface, are in docs/decisions/027-native-plugins.md.
 *
 * A plugin is a program like any other: once loaded it can do anything its user can.
 *
 * The library exports one function:
 *
 *     TERN_EXPORT const tern_plugin *tern_plugin_init(uint32_t abi);
 *
 * It gets the version of the interface of the tern that loads it and gives a description that stays
 * valid as long as the program runs, or NULL to refuse. The first field of the description is the
 * version the plugin was built for: tern reads nothing else of one with another version, and
 * refuses the plugin.
 *
 * Rules that the compiler does not check:
 *
 *  - Functions are called on the thread of the script, one at a time, and cannot be interrupted:
 *    one that does not return hangs the program. Do not keep a tern_call or anything of the
 *    arguments after returning, and do not use them from another thread.
 *  - The arguments belong to tern and are read-only.
 *  - What a result points at (the text of a string, the items of a list) must stay valid until the
 *    function has returned and tern has copied it, which it does at once: static data, data of the
 *    arguments, or memory from call->alloc. Never a local array. Tern never frees anything of the
 *    plugin, and the plugin never frees what call->alloc gave.
 *  - Nothing may unwind out of a function of the plugin: no C++ exception, no Rust panic, no
 *    longjmp past it. A plugin that lets one out ends the program.
 *  - Do not write to standard output or change the terminal while the program may be drawing.
 *  - The plugin is never unloaded.
 */
#ifndef TERN_PLUGIN_H
#define TERN_PLUGIN_H

#include <stddef.h>
#include <stdint.h>

/* The version of this interface. It changes when a plugin built before would not work. */
#define TERN_PLUGIN_ABI 1u

#if defined(_WIN32)
#define TERN_EXPORT __declspec(dllexport)
#elif defined(__GNUC__)
#define TERN_EXPORT __attribute__((visibility("default")))
#else
#define TERN_EXPORT
#endif

#ifdef __cplusplus
extern "C" {
#endif

/* The kinds of value, as tern_value.type. */
#define TERN_NONE 0u
#define TERN_BOOL 1u
#define TERN_INT 2u
#define TERN_FLOAT 3u
#define TERN_STR 4u
#define TERN_BYTES 5u
#define TERN_LIST 6u

/* What a function returns. Other numbers are taken as TERN_RUNTIME_ERROR. */
#define TERN_OK 0
#define TERN_RUNTIME_ERROR 1 /* raises RuntimeError */
#define TERN_VALUE_ERROR 2   /* raises ValueError */
#define TERN_TYPE_ERROR 3    /* raises TypeError */

typedef struct tern_value tern_value;

/*
 * A value. A script passes None, bool, int, float, str, and lists and tuples of these, which all
 * arrive as TERN_LIST; anything else is a TypeError before the plugin is called. Tern has no bytes
 * type, so TERN_BYTES never arrives: a plugin may return it, and the script gets a list of ints.
 */
struct tern_value {
    uint32_t type;
    union {
        int32_t boolean; /* 0 or 1 */
        int64_t integer;
        double number;
        /* UTF-8, of len bytes. Those from tern have a 0 byte after them; one may hold others. */
        struct {
            const char *data;
            size_t len;
        } str;
        struct {
            const uint8_t *data;
            size_t len;
        } bytes;
        struct {
            const tern_value *items;
            size_t len;
        } list;
    } as;
};

/* One call of a function. */
typedef struct tern_call tern_call;
struct tern_call {
    /*
     * Memory for a result, aligned for any value, which tern frees after it has copied the result.
     * NULL when more is asked for than tern gives (256 MB in one call).
     */
    void *(*alloc)(tern_call *call, size_t size);
};

/*
 * A function of the plugin. `result` starts as None. With a return other than TERN_OK, a string in
 * `result` is the message of the exception.
 */
typedef int32_t (*tern_function)(tern_call *call, const tern_value *args, size_t count,
                                 tern_value *result);

typedef struct tern_function_def {
    /* The name the script calls it by: letters, digits and _, not starting with __ or a digit. */
    const char *name;
    tern_function function;
} tern_function_def;

typedef struct tern_plugin {
    uint32_t abi; /* TERN_PLUGIN_ABI; this field stays first in every version */
    uint32_t count;
    const tern_function_def *functions;
} tern_plugin;

TERN_EXPORT const tern_plugin *tern_plugin_init(uint32_t abi);

#ifdef __cplusplus
}
#endif

#endif /* TERN_PLUGIN_H */
