#include <elf.h>
#include <stdio.h>
#include <string.h>
#include <sys/auxv.h>
#include <sys/utsname.h>

int main(void) {
    const Elf32_Phdr *p = (const Elf32_Phdr *)getauxval(AT_PHDR);
    unsigned long count = getauxval(AT_PHNUM);
    const Elf32_Ehdr *ld = (const Elf32_Ehdr *)getauxval(AT_BASE);
    const char *platform = (const char *)getauxval(AT_PLATFORM);
    const unsigned char *random = (const unsigned char *)getauxval(AT_RANDOM);
    struct utsname u;
    if (!p || !ld || !platform || !random || uname(&u) || count > 65535 || getauxval(AT_PHENT) != sizeof(*p))
        return 1;
    unsigned interp = 0, dynamic = 0, entropy = 0;
    for (unsigned long i = 0; i < count; ++i) {
        interp += p[i].p_type == PT_INTERP;
        dynamic += p[i].p_type == PT_DYNAMIC;
    }
    for (unsigned i = 0; i < 16; ++i) entropy |= random[i];
    // Compare only facilities that both machines advertise. Addresses and
    // extra CPU extensions on the host vary independently of the executable.
    printf("phent=%lu phnum=%lu interp=%u dynamic=%u base=%d entry=%d\n",
           getauxval(AT_PHENT), count, interp, dynamic, !memcmp(ld, ELFMAG, SELFMAG), getauxval(AT_ENTRY) != 0);
    printf("pagesz=%lu platform=%s machine=%s hwcap=%lx random=%d secure=%lu\n",
           getauxval(AT_PAGESZ), platform, u.machine, getauxval(AT_HWCAP) & 0x9b046UL, entropy != 0, getauxval(AT_SECURE));
    printf("AT_HWCAP=%08lx AT_HWCAP2=%08lx\n", getauxval(AT_HWCAP), getauxval(AT_HWCAP2));
    return 0;
}
