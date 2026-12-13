#define HEADER "pp_include_twice.h"
int main(void) {
    int x = 0;
#include HEADER
%:include HEADER
#include "nested/include.h"
    return x;
}
