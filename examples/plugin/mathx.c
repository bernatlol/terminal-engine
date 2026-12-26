/*
 * A small native plugin for Terminal Engine: what main.tern calls. Its interface is that of
 * include/tern_plugin.h.
 *
 * Build it from this folder, into the plugins folder of the project:
 *
 *     Linux    mkdir -p plugins && cc -shared -fPIC -O2 -I ../../include mathx.c -o plugins/mathx.so
 *     Windows  mkdir plugins && gcc -shared -O2 -static-libgcc -I ../../include mathx.c -o plugins/mathx.dll
 *     macOS    mkdir -p plugins && cc -dynamiclib -O2 -I ../../include mathx.c -o plugins/mathx.dylib
 */
#include <string.h>

#include "tern_plugin.h"

/* Ends a call with an exception of this kind. The message is static, so it stays valid. */
static int32_t fail(tern_value *result, int32_t kind, const char *message)
{
    result->type = TERN_STR;
    result->as.str.data = message;
    result->as.str.len = strlen(message);
    return kind;
}

/* shout(text): the text with its ASCII letters in capitals. */
static int32_t shout(tern_call *call, const tern_value *args, size_t count, tern_value *result)
{
    if (count != 1 || args[0].type != TERN_STR)
        return fail(result, TERN_TYPE_ERROR, "takes one str");

    size_t len = args[0].as.str.len;
    char *text = call->alloc(call, len);
    if (!text)
        return fail(result, TERN_RUNTIME_ERROR, "the text is too long");
    for (size_t i = 0; i < len; i++) {
        char c = args[0].as.str.data[i];
        text[i] = (c >= 'a' && c <= 'z') ? (char)(c - 'a' + 'A') : c;
    }

    result->type = TERN_STR;
    result->as.str.data = text;
    result->as.str.len = len;
    return TERN_OK;
}

/* primes(limit): the primes up to limit, as a list of ints. */
static int32_t primes(tern_call *call, const tern_value *args, size_t count, tern_value *result)
{
    if (count != 1 || args[0].type != TERN_INT)
        return fail(result, TERN_TYPE_ERROR, "takes one int");
    int64_t limit = args[0].as.integer;
    if (limit < 0 || limit > 10000000)
        return fail(result, TERN_VALUE_ERROR, "the limit is from 0 to 10000000");

    /* What a result points at comes from call->alloc: tern frees it once it has copied it. */
    size_t size = (size_t)limit + 1;
    unsigned char *composite = call->alloc(call, size);
    if (!composite)
        return fail(result, TERN_RUNTIME_ERROR, "out of memory");
    memset(composite, 0, size);
    size_t found = 0;
    for (size_t n = 2; n < size; n++) {
        if (composite[n])
            continue;
        found++;
        for (size_t multiple = n * n; multiple < size; multiple += n)
            composite[multiple] = 1;
    }

    tern_value *items = call->alloc(call, found * sizeof *items);
    if (!items)
        return fail(result, TERN_RUNTIME_ERROR, "out of memory");
    size_t at = 0;
    for (size_t n = 2; n < size; n++) {
        if (composite[n])
            continue;
        items[at].type = TERN_INT;
        items[at].as.integer = (int64_t)n;
        at++;
    }

    result->type = TERN_LIST;
    result->as.list.items = items;
    result->as.list.len = found;
    return TERN_OK;
}

/* mean(numbers): the mean of a list of ints and floats. */
static int32_t mean(tern_call *call, const tern_value *args, size_t count, tern_value *result)
{
    (void)call;
    if (count != 1 || args[0].type != TERN_LIST)
        return fail(result, TERN_TYPE_ERROR, "takes one list");
    size_t len = args[0].as.list.len;
    if (len == 0)
        return fail(result, TERN_VALUE_ERROR, "the list is empty");

    double sum = 0;
    for (size_t i = 0; i < len; i++) {
        const tern_value *item = &args[0].as.list.items[i];
        if (item->type == TERN_INT)
            sum += (double)item->as.integer;
        else if (item->type == TERN_FLOAT)
            sum += item->as.number;
        else
            return fail(result, TERN_TYPE_ERROR, "takes a list of numbers");
    }

    result->type = TERN_FLOAT;
    result->as.number = sum / (double)len;
    return TERN_OK;
}

static const tern_function_def functions[] = {
    {"shout", shout},
    {"primes", primes},
    {"mean", mean},
};

static const tern_plugin plugin = {
    TERN_PLUGIN_ABI,
    sizeof functions / sizeof functions[0],
    functions,
};

TERN_EXPORT const tern_plugin *tern_plugin_init(uint32_t abi)
{
    return abi == TERN_PLUGIN_ABI ? &plugin : NULL;
}
