#if !defined(__FILE__) || !defined(__LINE__)
#error missing __FILE__ or __LINE__
#endif

#define CUR_LINE __LINE__
#define NEW_LINE 50

int main(void) {
    int sum = 0;

#line 10 "virtual.c"
    sum += __LINE__;
    sum += CUR_LINE;

#line 20
    sum += __LINE__;

#line 1'00 "sep.c"
#if __LINE__ == 100
    sum += 7;
#endif

#if 0
#line 999 "ignored.c"
#endif
    sum += __LINE__;

#line NEW_LINE "from_macro.c"
    sum += __LINE__;

#line \
40
    sum += __LINE__;

#include "line_directive_inc.h"
    sum += inc_a + inc_b;
    sum += __LINE__;

    return sum % 251;
}
