/* SysV psABI §3.1.2: an array variable of 16+ bytes — static, global, or
   local — is 16-byte aligned, whatever its element alignment. This is a
   variable rule, not a type rule: `_Alignof(char[N])` stays 1 and an array
   inside a struct does not change the struct's layout. */

char g16[16];
char g24[24] = "x";
char g100[100];
static char s16[16] = "y";
static char s24[24];
static char s100[100];

struct member { long a; char b[32]; } m;

int check_static_locals(void) {
    static char ls16[16];
    static char ls24[24] = "z";
    static char ls100[100];
    if ((unsigned long)ls16 % 16) return 1;
    if ((unsigned long)ls24 % 16) return 2;
    if ((unsigned long)ls100 % 16) return 3;
    return 0;
}

int main(void) {
    char l16[16];
    char l24[24];
    char l100[100];
    extern char g24[];

    if ((unsigned long)g16 % 16) return 11;
    if ((unsigned long)g24 % 16) return 12;
    if ((unsigned long)g100 % 16) return 13;
    if ((unsigned long)s16 % 16) return 14;
    if ((unsigned long)s24 % 16) return 15;
    if ((unsigned long)s100 % 16) return 16;
    if ((unsigned long)l16 % 16) return 17;
    if ((unsigned long)l24 % 16) return 18;
    if ((unsigned long)l100 % 16) return 19;
    if (check_static_locals()) return 21;

    /* the type alignment and struct layout are unchanged */
    if (_Alignof(char[32]) != 1) return 22;
    if (_Alignof(char[100]) != 1) return 23;
    if (_Alignof(struct member) != 8) return 24;
    if ((unsigned long)(m.b - (char *)&m) != 8) return 25;
    if (sizeof(struct member) != 40) return 26;

    return 0;
}
