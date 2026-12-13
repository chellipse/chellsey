/* #include "..." resolves relative to CWD rather than the including file,
   and SourceManager::is_opened drops any second #include of the same file. */
int main(void) {
    int x = 0;
#include "pp_include_twice.h"
#include "pp_include_twice.h"
    return x;
}
