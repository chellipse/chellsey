/* Static-storage objects declared through typedef names (N3220 6.7.8) and
   carrying attributes that do not change code generation: standard
   `[[maybe_unused]]` and GNU `unused`/`used`, before the declaration or
   after the declarator. Redeclarations through a typedef name denote the
   same entity as plain spellings of the type. */
typedef int T;
typedef T Arr[3];
typedef const char *Str;
typedef unsigned long Size;

static T g = 3;
extern T g;
extern int g;
T tentative;
extern T defined_later;
Arr table;
extern int table[3];
Str name = "typedef";
const Size *size_ptr = 0;
[[maybe_unused]] static int unused_obj;
int after_declarator __attribute__((unused)) = 4;
__attribute__((unused)) static T both = 5;
[[maybe_unused]] T pair_a = 1, *pair_b = &pair_a;
static int kept __attribute__((used)) = 6;

int main(void) {
    typedef long L;
    static L counter = 7;
    [[maybe_unused]] static int quiet;
    extern T tentative;
    tentative += 10;
    table[2] = 2;
    /* 3 + 10 + 2 + 't' (116) + 4 + 5 + 1 + 6 + 7 + 9 = 163 */
    return g + tentative + table[2] + name[0] + after_declarator + both + *pair_b + kept +
           (int)counter + defined_later + (size_ptr != 0);
}

T defined_later = 9;
