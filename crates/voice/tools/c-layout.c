#include <stddef.h>
#include <stdio.h>
#include "c-api.h"

#define SIZE(name, type) printf("  \"%s\": %zu,\n", name, sizeof(type))
#define AT(name, type, field) printf("  \"%s\": %zu,\n", name, offsetof(type, field))

int main(void) {
  printf("{\n");
  SIZE("OfflineRecognizerConfig", SherpaOnnxOfflineRecognizerConfig);
  SIZE("OfflineModelConfig", SherpaOnnxOfflineModelConfig);
  AT("OfflineModelConfig.cohere_transcribe", SherpaOnnxOfflineModelConfig, cohere_transcribe);
  AT("OfflineModelConfig.tokens", SherpaOnnxOfflineModelConfig, tokens);
  AT("OfflineModelConfig.provider", SherpaOnnxOfflineModelConfig, provider);
  AT("OfflineModelConfig.model_type", SherpaOnnxOfflineModelConfig, model_type);
  AT("OfflineModelConfig.whisper", SherpaOnnxOfflineModelConfig, whisper);
  AT("OfflineModelConfig.funasr_nano", SherpaOnnxOfflineModelConfig, funasr_nano);
  AT("OfflineModelConfig.qwen3_asr", SherpaOnnxOfflineModelConfig, qwen3_asr);
  AT("OfflineRecognizerConfig.model_config", SherpaOnnxOfflineRecognizerConfig, model_config);
  AT("OfflineRecognizerConfig.lm_config", SherpaOnnxOfflineRecognizerConfig, lm_config);
  AT("OfflineRecognizerConfig.hr", SherpaOnnxOfflineRecognizerConfig, hr);
  AT("OfflineRecognizerConfig.ctc_fst_decoder_config", SherpaOnnxOfflineRecognizerConfig, ctc_fst_decoder_config);
  SIZE("VadModelConfig", SherpaOnnxVadModelConfig);
  AT("VadModelConfig.provider", SherpaOnnxVadModelConfig, provider);
  AT("VadModelConfig.ten_vad", SherpaOnnxVadModelConfig, ten_vad);
  SIZE("TtsConfig", SherpaOnnxOfflineTtsConfig);
  SIZE("TtsModelConfig", SherpaOnnxOfflineTtsModelConfig);
  AT("TtsModelConfig.provider", SherpaOnnxOfflineTtsModelConfig, provider);
  AT("TtsModelConfig.supertonic", SherpaOnnxOfflineTtsModelConfig, supertonic);
  AT("TtsConfig.max_num_sentences", SherpaOnnxOfflineTtsConfig, max_num_sentences);
  AT("TtsConfig.silence_scale", SherpaOnnxOfflineTtsConfig, silence_scale);
  SIZE("GenerationConfig", SherpaOnnxGenerationConfig);
  AT("GenerationConfig.num_steps", SherpaOnnxGenerationConfig, num_steps);
  AT("GenerationConfig.extra", SherpaOnnxGenerationConfig, extra);
  AT("GenerationConfig.tokens_num_sentences", SherpaOnnxGenerationConfig, tokens_num_sentences);
  printf("  \"GeneratedAudio\": %zu\n}\n", sizeof(SherpaOnnxGeneratedAudio));
  return 0;
}
