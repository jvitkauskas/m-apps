/* SPDX-License-Identifier: MPL-2.0
 * Copyright (C) 2026 Charles Vestal */
/* FatFs's disk on a computer: a card image file (share_disk_open), for tests/share_card_host.rs. */
#include <stdio.h>
#include "fatfs/ff.h"
#include "fatfs/diskio.h"

static FILE *img;
int share_disk_open(const char *path)
{
    img = fopen(path, "r+b");
    return img ? 0 : -1;
}
DSTATUS disk_initialize(BYTE pdrv) { (void)pdrv; return img ? 0 : STA_NOINIT; }
DSTATUS disk_status(BYTE pdrv) { (void)pdrv; return img ? 0 : STA_NOINIT; }
DRESULT disk_read(BYTE pdrv, BYTE *buff, LBA_t sector, UINT count)
{
    (void)pdrv;
    if (fseek(img, (long)sector * 512L, SEEK_SET) || fread(buff, 512, count, img) != count)
        return RES_ERROR;
    return RES_OK;
}
DRESULT disk_write(BYTE pdrv, const BYTE *buff, LBA_t sector, UINT count)
{
    (void)pdrv;
    if (fseek(img, (long)sector * 512L, SEEK_SET) || fwrite(buff, 512, count, img) != count)
        return RES_ERROR;
    return RES_OK;
}
DRESULT disk_ioctl(BYTE pdrv, BYTE cmd, void *buff)
{
    (void)pdrv, (void)buff;
    if (cmd == CTRL_SYNC)
        fflush(img);
    return RES_OK;
}
