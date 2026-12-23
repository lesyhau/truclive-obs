/*
 * Prints the offsets and sizes the plugin's hand-written bindings (crates/truclive-obs/src/obs.rs) assert,
 * as the C compiler lays out OBS Studio's own headers. It calls nothing in libobs, so it links without it.
 * From a Visual Studio x64 developer prompt, with an OBS Studio source tree of the version to check:
 *
 *   cl /nologo /I <stub> /I <obs-studio>\libobs tools\layout-check.c /Fe:target\layout-check.exe
 *
 * where <stub> holds an obsconfig.h (CMake generates the real one; any paths do, as none affects a layout):
 *
 *   #define OBS_DATA_PATH "../../data"
 *   #define OBS_PLUGIN_PATH "../../obs-plugins/64bit"
 *   #define OBS_PLUGIN_DESTINATION "obs-plugins/64bit"
 *   #define OBS_RELEASE_CANDIDATE 0
 *   #define OBS_BETA 0
 *
 * Expected (OBS Studio 33.0.1, MSVC x64): get_name 16, type_data 216, icon_type 288, media_play_pause 296,
 * obs_source_audio frames 64, samples_per_sec 76, timestamp 80, size 88.
 *
 * Copyright (C) 2026 Le Sy Hau. GPL-2.0-or-later.
 */
#include <stddef.h>
#include <stdio.h>
#include <obs-module.h>

int main(void)
{
	printf("obs_source_info.get_name %zu\n", offsetof(struct obs_source_info, get_name));
	printf("obs_source_info.type_data %zu\n", offsetof(struct obs_source_info, type_data));
	printf("obs_source_info.icon_type %zu\n", offsetof(struct obs_source_info, icon_type));
	printf("obs_source_info.media_play_pause %zu\n", offsetof(struct obs_source_info, media_play_pause));
	printf("obs_source_info sizeof %zu\n", sizeof(struct obs_source_info));
	printf("obs_source_audio.frames %zu\n", offsetof(struct obs_source_audio, frames));
	printf("obs_source_audio.samples_per_sec %zu\n", offsetof(struct obs_source_audio, samples_per_sec));
	printf("obs_source_audio.timestamp %zu\n", offsetof(struct obs_source_audio, timestamp));
	printf("obs_source_audio sizeof %zu\n", sizeof(struct obs_source_audio));
	printf("OBS_SOURCE_TYPE_INPUT %d\n", (int)OBS_SOURCE_TYPE_INPUT);
	printf("OBS_SOURCE_AUDIO %d\n", OBS_SOURCE_AUDIO);
	printf("OBS_SOURCE_DO_NOT_DUPLICATE %d\n", OBS_SOURCE_DO_NOT_DUPLICATE);
	printf("OBS_ICON_TYPE_AUDIO_INPUT %d\n", (int)OBS_ICON_TYPE_AUDIO_INPUT);
	printf("AUDIO_FORMAT_FLOAT %d\n", (int)AUDIO_FORMAT_FLOAT);
	printf("SPEAKERS_MONO %d\n", (int)SPEAKERS_MONO);
	printf("SPEAKERS_STEREO %d\n", (int)SPEAKERS_STEREO);
	printf("LOG_ERROR %d LOG_WARNING %d LOG_INFO %d LOG_DEBUG %d\n", LOG_ERROR, LOG_WARNING, LOG_INFO, LOG_DEBUG);
	printf("LIBOBS_API_VER %u\n", (unsigned)LIBOBS_API_VER);
	return 0;
}
