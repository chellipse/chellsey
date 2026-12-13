// error: predefined
/* Mandatory predefined macro names __FILE__, __DATE__, and __TIME__ must not be
   redefined (N3220 6.10.10.1p4, 6.10.10.2p1). gcc -pedantic-errors rejects all
   three; chellsey only guards __LINE__ and PREDEFINED_NUMBERS. */
#define __FILE__ 1
int main(void) { return 0; }
// ---
// error: predefined
#define __DATE__ 1
int main(void) { return 0; }
// ---
// error: predefined
#define __TIME__ 1
int main(void) { return 0; }
