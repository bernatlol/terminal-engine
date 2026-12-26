/*
 * The plugin of the tests (tests/plugins.rs): it hands values back and breaks the rules on demand.
 * Built in variants: WRONG_ABI, NO_INIT, REFUSE, BAD_TABLE.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "tern_plugin.h"

_Static_assert(sizeof(tern_value) == 8 + 2 * sizeof(void *) || sizeof(void *) != 8,
               "tern_value is 24 bytes where pointers are 8");

/* Says that the library was loaded, before anything of it is called. */
__attribute__((constructor)) static void loaded(void)
{
    const char *marker = getenv("TERN_TEST_MARKER");
    if (marker) {
        FILE *file = fopen(marker, "a");
        if (file) {
            fputs("loaded\n", file);
            fclose(file);
        }
    }
}

static int32_t says(tern_value *result, int32_t status, const char *text, size_t len)
{
    result->type = TERN_STR;
    result->as.str.data = text;
    result->as.str.len = len;
    return status;
}

#define FUNCTION(name)                                                                             \
    static int32_t name(tern_call *call, const tern_value *args, size_t count, tern_value *result)

#define UNUSED (void)call, (void)args, (void)count, (void)result

/* The first argument, as it came: what a result points at may be in the arguments. */
FUNCTION(echo)
{
    UNUSED;
    if (count > 0)
        *result = args[0];
    return TERN_OK;
}

FUNCTION(count_of)
{
    UNUSED;
    result->type = TERN_INT;
    result->as.integer = (int64_t)count;
    return TERN_OK;
}

FUNCTION(type_of)
{
    UNUSED;
    result->type = TERN_INT;
    result->as.integer = count > 0 ? (int64_t)args[0].type : -1;
    return TERN_OK;
}

/* A string has a 0 after its last byte. */
FUNCTION(terminated)
{
    UNUSED;
    result->type = TERN_BOOL;
    result->as.boolean = count == 1 && args[0].type == TERN_STR &&
                         args[0].as.str.data[args[0].as.str.len] == 0;
    return TERN_OK;
}

FUNCTION(some_bytes)
{
    static const uint8_t data[] = {0, 1, 255};
    UNUSED;
    result->type = TERN_BYTES;
    result->as.bytes.data = data;
    result->as.bytes.len = sizeof data;
    return TERN_OK;
}

FUNCTION(calls)
{
    static int64_t made;
    UNUSED;
    result->type = TERN_INT;
    result->as.integer = ++made;
    return TERN_OK;
}

FUNCTION(fail_runtime)
{
    UNUSED;
    return says(result, TERN_RUNTIME_ERROR, "no luck", 7);
}

FUNCTION(fail_value)
{
    UNUSED;
    return says(result, TERN_VALUE_ERROR, "not that", 8);
}

FUNCTION(fail_type)
{
    UNUSED;
    return says(result, TERN_TYPE_ERROR, "not such", 8);
}

FUNCTION(fail_oddly)
{
    UNUSED;
    return 99;
}

FUNCTION(bad_utf8)
{
    UNUSED;
    return says(result, TERN_OK, "\xff\xfe", 2);
}

FUNCTION(bad_type)
{
    UNUSED;
    result->type = 1234;
    return TERN_OK;
}

FUNCTION(bad_null)
{
    UNUSED;
    return says(result, TERN_OK, NULL, 10);
}

FUNCTION(bad_length)
{
    UNUSED;
    result->type = TERN_LIST;
    result->as.list.items = result;
    result->as.list.len = (size_t)-1;
    return TERN_OK;
}

FUNCTION(bad_loop)
{
    static tern_value loop;
    UNUSED;
    loop.type = TERN_LIST;
    loop.as.list.items = &loop;
    loop.as.list.len = 1;
    *result = loop;
    return TERN_OK;
}

FUNCTION(too_much_memory)
{
    UNUSED;
    result->type = TERN_BOOL;
    result->as.boolean = call->alloc(call, (size_t)-1) == NULL &&
                         call->alloc(call, (size_t)1 << 40) == NULL && call->alloc(call, 0) != NULL;
    return TERN_OK;
}

/* A fault, as a mistake of a plugin makes. */
FUNCTION(crash)
{
    static int *volatile nowhere;
    UNUSED;
    *nowhere = 1;
    return TERN_OK;
}

static const tern_function_def functions[] = {
    {"echo", echo},
    {"count_of", count_of},
    {"type_of", type_of},
    {"terminated", terminated},
    {"some_bytes", some_bytes},
    {"calls", calls},
    {"fail_runtime", fail_runtime},
    {"fail_value", fail_value},
    {"fail_type", fail_type},
    {"fail_oddly", fail_oddly},
    {"bad_utf8", bad_utf8},
    {"bad_type", bad_type},
    {"bad_null", bad_null},
    {"bad_length", bad_length},
    {"bad_loop", bad_loop},
    {"too_much_memory", too_much_memory},
    {"crash", crash},
};

#if defined(BAD_TABLE)
static const tern_function_def bad[] = {{"__init__", echo}};
#endif

#if !defined(NO_INIT)
TERN_EXPORT const tern_plugin *tern_plugin_init(uint32_t abi)
{
    static tern_plugin plugin;
    (void)abi;
#if defined(REFUSE)
    return NULL;
#elif defined(WRONG_ABI)
    /* A description of a later version: only its first field may be read. */
    static const uint32_t later[] = {2};
    return (const tern_plugin *)later;
#else
    plugin.abi = TERN_PLUGIN_ABI;
    plugin.count = sizeof functions / sizeof functions[0];
    plugin.functions = functions;
#if defined(BAD_TABLE)
    plugin.count = 1;
    plugin.functions = bad;
#endif
    return &plugin;
#endif
}
#endif
