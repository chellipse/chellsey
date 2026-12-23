// std: gnu17

#include <stdio.h>

#line 100 "first.c"
#define GET_LINE() __builtin_LINE()
#define GET_FILE() __builtin_FILE()
#define CALL(fn) (fn)()
static const char *outside = __builtin_FUNCTION();
static const char *file = __builtin_FILE();
enum { line = __builtin_LINE() };

_Static_assert(__builtin_types_compatible_p(__typeof__(__builtin_LINE()), int), "line type");
_Static_assert(__builtin_types_compatible_p(__typeof__(__builtin_FILE()), const char *), "file type");

static void show(void) {
    printf("%s %d %s %d\n", __builtin_FUNCTION(), GET_LINE(), GET_FILE(), CALL(__builtin_LINE));
}

#line 200 "second.c"
int main(void) {
    show();
    printf("[%s] %s %d %s %s\n", outside, file, line, __builtin_FUNCTION(), GET_FILE());
    printf("%d %d\n", (__builtin_LINE)()
                    , GET_LINE(
                      ));
    return 0;
}
