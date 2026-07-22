// SPDX-License-Identifier: MPL-2.0 OR GPL-2.0-or-later
// Golden-vector dumper: links the real libcapsimage (SPS) v5 and prints, per (cyl,head), the
// decoded track as JSON — the independent oracle for drawbridge's Rust IPF decoder. Uses only
// the public CapsLibAll.h contract; the library and .ipf images are never vendored.
//
//   caps_dump FILE.ipf [only_cyl]
//
// v5 API: CapsTrackInfoT2 + OVLBIT|TRKBIT, so tracklen/overlap come back in BITS (the decoder's
// target). Weak-bit spans are read per area via CAPSGetInfo(cgiitWeak). Lock flags mirror the
// ADFWriter write path plus the density flags needed to populate timebuf.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "CapsLibAll.h"

static void put_hex(const UBYTE *p, UDWORD n) {
    static const char h[] = "0123456789abcdef";
    for (UDWORD i = 0; i < n; i++) { putchar(h[p[i] >> 4]); putchar(h[p[i] & 15]); }
}

int main(int argc, char **argv) {
    if (argc < 2) { fprintf(stderr, "usage: %s FILE.ipf [only_cyl]\n", argv[0]); return 2; }
    long only_cyl = (argc >= 3) ? strtol(argv[2], NULL, 10) : -1;

    if (CAPSInit() != imgeOk) { fprintf(stderr, "CAPSInit failed\n"); return 1; }
    SDWORD id = CAPSAddImage();
    if (CAPSLockImage(id, argv[1]) != imgeOk) { fprintf(stderr, "CAPSLockImage failed\n"); return 1; }

    struct CapsImageInfo cii;
    CAPSGetImageInfo(&cii, id);
    printf("{\"kind\":\"info\",\"type\":%u,\"release\":%u,\"revision\":%u,"
           "\"mincyl\":%u,\"maxcyl\":%u,\"minhead\":%u,\"maxhead\":%u}\n",
           cii.type, cii.release, cii.revision,
           cii.mincylinder, cii.maxcylinder, cii.minhead, cii.maxhead);

    // INDEX: rotate to index (matches the decoder). DEN*: populate timebuf. TYPE: request the
    // T2 layout. OVLBIT/TRKBIT: report overlap and tracklen in bits, buffer bit-packed.
    UDWORD flags = DI_LOCK_INDEX | DI_LOCK_DENVAR | DI_LOCK_DENAUTO | DI_LOCK_DENNOISE
                 | DI_LOCK_UPDATEFD | DI_LOCK_TYPE | DI_LOCK_OVLBIT | DI_LOCK_TRKBIT;
    const char *fenv = getenv("CAPS_FLAGS");
    if (fenv) flags = (UDWORD)strtoul(fenv, NULL, 0);

    for (UDWORD cyl = cii.mincylinder; cyl <= cii.maxcylinder; cyl++) {
        if (only_cyl >= 0 && (long)cyl != only_cyl) continue;
        for (UDWORD head = cii.minhead; head <= cii.maxhead; head++) {
            struct CapsTrackInfoT2 ti;
            memset(&ti, 0, sizeof ti);
            ti.type = 2; // request the T2 structure layout (DI_LOCK_TYPE)
            SDWORD r = CAPSLockTrack(&ti, id, cyl, head, flags);
            printf("{\"kind\":\"track\",\"cyl\":%u,\"head\":%u,\"r\":%d", cyl, head, (int)r);
            if (r == imgeOk) {
                UDWORD bytes = (ti.tracklen + 7) / 8; // TRKBIT: tracklen is bits, buffer bit-packed
                printf(",\"tracklen_bits\":%u,\"overlap_bits\":%d,\"startbit\":%u,"
                       "\"wseed\":%u,\"weakcnt\":%u,\"timelen\":%u",
                       ti.tracklen, (int)ti.overlap, ti.startbit, ti.wseed, ti.weakcnt, ti.timelen);
                printf(",\"trackbuf\":\"");
                if (ti.trackbuf && bytes) put_hex(ti.trackbuf, bytes);
                printf("\",\"timebuf\":[");
                for (UDWORD i = 0; i < ti.timelen; i++)
                    printf("%s%u", i ? "," : "", ti.timebuf ? ti.timebuf[i] : 0);
                printf("],\"weak\":[");
                for (UDWORD i = 0; i < ti.weakcnt; i++) {
                    struct CapsDataInfo di;
                    memset(&di, 0, sizeof di);
                    if (CAPSGetInfo(&di, id, cyl, head, cgiitWeak, i) == imgeOk)
                        printf("%s{\"start\":%u,\"size\":%u}", i ? "," : "", di.start, di.size);
                }
                printf("]");
            }
            printf("}\n");
            CAPSUnlockTrack(id, cyl, head);
        }
    }
    CAPSUnlockImage(id);
    CAPSRemImage(id);
    CAPSExit();
    return 0;
}
