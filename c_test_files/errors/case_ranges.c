// error: duplicate case value
int main(void) {
    switch (1) {
    case 1 ... 5: return 0;
    case 3: return 1;
    }
    return 2;
}
// ---
// error: duplicate (or overlapping) case range
int main(void) {
    switch (1) {
    case 3: return 0;
    case 1 ... 5: return 1;
    }
    return 2;
}
// ---
// error: duplicate (or overlapping) case range
int main(void) {
    switch (1) {
    case 1 ... 5: return 0;
    case 5 ... 10: return 1;
    }
    return 2;
}
// ---
// error: duplicate (or overlapping) case range
int main(void) {
    switch (1) {
    case 5 ... 10: return 0;
    case 1 ... 5: return 1;
    }
    return 2;
}
// ---
// error: duplicate case value
int main(void) {
    switch (1) {
    case 3 ... 3: return 0;
    case 3: return 1;
    }
    return 2;
}
// ---
// error: `case` label not within a switch
int main(void) { case 1 ... 3: return 0; }
// ---
// error: case label is not an integer constant expression
int main(void) {
    int n = 5;
    switch (1) {
    case 1 ... n: return 0;
    }
    return 1;
}
// ---
// error: case label is not an integer constant expression
int main(void) {
    int n = 1;
    switch (1) {
    case n ... 5: return 0;
    }
    return 1;
}
