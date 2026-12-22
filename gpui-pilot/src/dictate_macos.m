#import <AVFoundation/AVFoundation.h>
#import <Foundation/Foundation.h>
#import <Speech/Speech.h>
#include <math.h>
#include <stdint.h>

typedef void (*GanninDictateTextFn)(uint64_t gen, const char *text, int is_final);
typedef void (*GanninDictateLevelFn)(uint64_t gen, float level);
typedef void (*GanninDictateStateFn)(uint64_t gen, int state, const char *error);

// state values mirrored in dictate.rs:
// 0 = idle/ended, 1 = listening, 2 = error
enum {
    GANNIN_DICTATE_ENDED = 0,
    GANNIN_DICTATE_LISTENING = 1,
    GANNIN_DICTATE_ERROR = 2,
};

static dispatch_queue_t g_queue = nil;
static uint64_t g_generation = 0;
static AVAudioEngine *g_engine = nil;
static SFSpeechAudioBufferRecognitionRequest *g_request = nil;
static SFSpeechRecognitionTask *g_task = nil;
static SFSpeechRecognizer *g_recognizer = nil;
static BOOL g_tap_installed = NO;
static BOOL g_stopping = NO;
static CFAbsoluteTime g_last_level_ts = 0;

static GanninDictateTextFn g_text_cb = NULL;
static GanninDictateLevelFn g_level_cb = NULL;
static GanninDictateStateFn g_state_cb = NULL;

static void ensure_queue(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        g_queue = dispatch_queue_create("dev.andon.gannin.dictate", DISPATCH_QUEUE_SERIAL);
    });
}

static void emit_state(uint64_t gen, int state, NSString *error) {
    if (g_state_cb != NULL) {
        const char *err_utf8 = error ? [error UTF8String] : NULL;
        g_state_cb(gen, state, err_utf8);
    }
}

static void emit_text(uint64_t gen, NSString *text, BOOL is_final) {
    if (g_text_cb != NULL && text != nil) {
        g_text_cb(gen, [text UTF8String], is_final ? 1 : 0);
    }
}

static void teardown_locked(void) {
    if (g_engine != nil) {
        @try {
            if (g_tap_installed) {
                [g_engine.inputNode removeTapOnBus:0];
                g_tap_installed = NO;
            }
            if (g_engine.isRunning) {
                [g_engine stop];
            }
        } @catch (NSException *ignored) {
            (void)ignored;
        }
        g_engine = nil;
    }
    if (g_request != nil) {
        @try {
            [g_request endAudio];
        } @catch (NSException *ignored) {
            (void)ignored;
        }
        g_request = nil;
    }
    if (g_task != nil) {
        @try {
            [g_task cancel];
        } @catch (NSException *ignored) {
            (void)ignored;
        }
        g_task = nil;
    }
    g_recognizer = nil;
    g_stopping = NO;
}

static void begin_recording_locked(uint64_t gen) {
    if (gen != g_generation) {
        return;
    }

    SFSpeechRecognizer *recognizer = [[SFSpeechRecognizer alloc] initWithLocale:[NSLocale currentLocale]];
    if (recognizer == nil || !recognizer.isAvailable) {
        recognizer = [[SFSpeechRecognizer alloc] initWithLocale:[NSLocale localeWithLocaleIdentifier:@"en-US"]];
    }
    if (recognizer == nil || !recognizer.isAvailable) {
        emit_state(gen, GANNIN_DICTATE_ERROR, @"Speech recognition is currently unavailable on this Mac.");
        return;
    }

    AVAudioEngine *engine = [[AVAudioEngine alloc] init];
    AVAudioInputNode *inputNode = engine.inputNode;
    AVAudioFormat *format = [inputNode outputFormatForBus:0];
    if (format == nil || format.sampleRate <= 0 || format.channelCount == 0) {
        emit_state(gen, GANNIN_DICTATE_ERROR, @"No microphone input device is available.");
        return;
    }

    SFSpeechAudioBufferRecognitionRequest *request = [[SFSpeechAudioBufferRecognitionRequest alloc] init];
    request.shouldReportPartialResults = YES;
    if (@available(macOS 13.0, *)) {
        request.addsPunctuation = YES;
    }

    g_recognizer = recognizer;
    g_engine = engine;
    g_request = request;
    g_stopping = NO;
    g_last_level_ts = 0;

    @try {
        [inputNode installTapOnBus:0
                        bufferSize:1024
                            format:format
                             block:^(AVAudioPCMBuffer *buffer, AVAudioTime *when) {
                                 (void)when;
                                 [request appendAudioPCMBuffer:buffer];
                                 if (g_level_cb != NULL && buffer.floatChannelData != NULL && buffer.frameLength > 0) {
                                     CFAbsoluteTime now = CFAbsoluteTimeGetCurrent();
                                     if (now - g_last_level_ts >= 0.06) {
                                         g_last_level_ts = now;
                                         const float *samples = buffer.floatChannelData[0];
                                         AVAudioFrameCount frames = buffer.frameLength;
                                         double sum = 0.0;
                                         for (AVAudioFrameCount i = 0; i < frames; i++) {
                                             double s = samples[i];
                                             sum += s * s;
                                         }
                                         float rms = (float)sqrt(sum / (double)frames);
                                         float level = fminf(1.0f, rms * 8.0f);
                                         g_level_cb(gen, level);
                                     }
                                 }
                             }];
        g_tap_installed = YES;

        [engine prepare];
        NSError *startErr = nil;
        if (![engine startAndReturnError:&startErr]) {
            teardown_locked();
            NSString *msg = startErr ? startErr.localizedDescription : @"Couldn't start microphone capture.";
            emit_state(gen, GANNIN_DICTATE_ERROR, msg);
            return;
        }
    } @catch (NSException *ex) {
        teardown_locked();
        NSString *msg = ex.reason ?: @"Couldn't access the microphone.";
        emit_state(gen, GANNIN_DICTATE_ERROR, msg);
        return;
    }

    g_task = [recognizer recognitionTaskWithRequest:request
                                      resultHandler:^(SFSpeechRecognitionResult *result, NSError *error) {
                                          dispatch_async(g_queue, ^{
                                              if (gen != g_generation) {
                                                  return;
                                              }
                                              if (result != nil) {
                                                  NSString *text = result.bestTranscription.formattedString;
                                                  emit_text(gen, text, result.isFinal);
                                                  if (result.isFinal) {
                                                      teardown_locked();
                                                      emit_state(gen, GANNIN_DICTATE_ENDED, nil);
                                                      return;
                                                  }
                                              }
                                              if (error != nil) {
                                                  BOOL was_stopping = g_stopping;
                                                  teardown_locked();
                                                  // Code 216/301 = cancelled, 1110 = no speech detected.
                                                  BOOL benign = was_stopping || error.code == 216 || error.code == 301 || error.code == 1110;
                                                  if (benign) {
                                                      emit_state(gen, GANNIN_DICTATE_ENDED, nil);
                                                  } else {
                                                      emit_state(gen, GANNIN_DICTATE_ERROR, error.localizedDescription);
                                                  }
                                              }
                                          });
                                      }];

    emit_state(gen, GANNIN_DICTATE_LISTENING, nil);
}

void gannin_dictate_set_callbacks(GanninDictateTextFn text_cb, GanninDictateLevelFn level_cb, GanninDictateStateFn state_cb) {
    ensure_queue();
    dispatch_sync(g_queue, ^{
        g_text_cb = text_cb;
        g_level_cb = level_cb;
        g_state_cb = state_cb;
    });
}

void gannin_dictate_start(uint64_t gen) {
    ensure_queue();
    dispatch_async(g_queue, ^{
        teardown_locked();
        g_generation = gen;

        NSBundle *bundle = [NSBundle mainBundle];
        NSString *micDesc = [bundle objectForInfoDictionaryKey:@"NSMicrophoneUsageDescription"];
        NSString *speechDesc = [bundle objectForInfoDictionaryKey:@"NSSpeechRecognitionUsageDescription"];
        if (micDesc.length == 0 || speechDesc.length == 0) {
            emit_state(gen, GANNIN_DICTATE_ERROR, @"Launch Gannin.app to use voice dictation (macOS requires an app bundle with microphone and speech permissions).");
            return;
        }

        void (^checkMicAndStart)(void) = ^{
            AVAuthorizationStatus micStatus = [AVCaptureDevice authorizationStatusForMediaType:AVMediaTypeAudio];
            if (micStatus == AVAuthorizationStatusAuthorized) {
                begin_recording_locked(gen);
            } else if (micStatus == AVAuthorizationStatusNotDetermined) {
                [AVCaptureDevice requestAccessForMediaType:AVMediaTypeAudio
                                         completionHandler:^(BOOL granted) {
                                             dispatch_async(g_queue, ^{
                                                 if (gen != g_generation) {
                                                     return;
                                                 }
                                                 if (granted) {
                                                     begin_recording_locked(gen);
                                                 } else {
                                                     emit_state(gen, GANNIN_DICTATE_ERROR, @"Enable Microphone access for Gannin in System Settings → Privacy & Security → Microphone.");
                                                 }
                                             });
                                         }];
            } else {
                emit_state(gen, GANNIN_DICTATE_ERROR, @"Enable Microphone access for Gannin in System Settings → Privacy & Security → Microphone.");
            }
        };

        SFSpeechRecognizerAuthorizationStatus speechStatus = [SFSpeechRecognizer authorizationStatus];
        if (speechStatus == SFSpeechRecognizerAuthorizationStatusAuthorized) {
            checkMicAndStart();
        } else if (speechStatus == SFSpeechRecognizerAuthorizationStatusNotDetermined) {
            [SFSpeechRecognizer requestAuthorization:^(SFSpeechRecognizerAuthorizationStatus status) {
                dispatch_async(g_queue, ^{
                    if (gen != g_generation) {
                        return;
                    }
                    if (status == SFSpeechRecognizerAuthorizationStatusAuthorized) {
                        checkMicAndStart();
                    } else {
                        emit_state(gen, GANNIN_DICTATE_ERROR, @"Enable Speech Recognition for Gannin in System Settings → Privacy & Security → Speech Recognition.");
                    }
                });
            }];
        } else {
            emit_state(gen, GANNIN_DICTATE_ERROR, @"Enable Speech Recognition for Gannin in System Settings → Privacy & Security → Speech Recognition.");
        }
    });
}

void gannin_dictate_stop(uint64_t gen) {
    ensure_queue();
    dispatch_async(g_queue, ^{
        if (gen != g_generation) {
            return;
        }
        g_stopping = YES;
        if (g_engine != nil) {
            @try {
                if (g_tap_installed) {
                    [g_engine.inputNode removeTapOnBus:0];
                    g_tap_installed = NO;
                }
                if (g_engine.isRunning) {
                    [g_engine stop];
                }
            } @catch (NSException *ignored) {
                (void)ignored;
            }
            g_engine = nil;
        }
        if (g_request != nil) {
            @try {
                [g_request endAudio];
            } @catch (NSException *ignored) {
                (void)ignored;
            }
        }
        // Give the recognizer a short moment to flush its final transcription,
        // then guarantee cleanup so the UI never hangs in Stopping.
        dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(800 * NSEC_PER_MSEC)), g_queue, ^{
            if (gen == g_generation && g_stopping) {
                teardown_locked();
                emit_state(gen, GANNIN_DICTATE_ENDED, nil);
            }
        });
    });
}

void gannin_dictate_cancel(uint64_t gen) {
    ensure_queue();
    dispatch_async(g_queue, ^{
        if (gen != g_generation) {
            return;
        }
        teardown_locked();
        emit_state(gen, GANNIN_DICTATE_ENDED, nil);
    });
}

// MARK: - Native Text-to-Speech (AVSpeechSynthesizer)

typedef void (*GanninTtsStateFn)(int speaking);
typedef void (*GanninTtsVoiceFn)(const char *identifier, const char *name, const char *language, int quality, void *ctx);

static GanninTtsStateFn g_tts_state_cb = NULL;
static AVSpeechSynthesizer *g_synth = nil;
static NSMutableSet<AVSpeechUtterance *> *g_active_utterances = nil;

@interface GanninTtsDelegate : NSObject <AVSpeechSynthesizerDelegate>
@end

@implementation GanninTtsDelegate

- (void)speechSynthesizer:(AVSpeechSynthesizer *)synthesizer didStartSpeechUtterance:(AVSpeechUtterance *)utterance {
    (void)synthesizer;
    (void)utterance;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (g_tts_state_cb != NULL) {
            g_tts_state_cb(1);
        }
    });
}

- (void)speechSynthesizer:(AVSpeechSynthesizer *)synthesizer didFinishSpeechUtterance:(AVSpeechUtterance *)utterance {
    (void)synthesizer;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (utterance != nil) {
            [g_active_utterances removeObject:utterance];
        }
        if (g_active_utterances.count == 0 && g_tts_state_cb != NULL) {
            g_tts_state_cb(0);
        }
    });
}

- (void)speechSynthesizer:(AVSpeechSynthesizer *)synthesizer didCancelSpeechUtterance:(AVSpeechUtterance *)utterance {
    (void)synthesizer;
    dispatch_async(dispatch_get_main_queue(), ^{
        if (utterance != nil) {
            [g_active_utterances removeObject:utterance];
        }
        if (g_active_utterances.count == 0 && g_tts_state_cb != NULL) {
            g_tts_state_cb(0);
        }
    });
}

@end

static GanninTtsDelegate *g_tts_delegate = nil;

static void ensure_synth_on_main(void) {
    if (g_synth == nil) {
        g_synth = [[AVSpeechSynthesizer alloc] init];
        g_tts_delegate = [[GanninTtsDelegate alloc] init];
        g_synth.delegate = g_tts_delegate;
    }
    if (g_active_utterances == nil) {
        g_active_utterances = [NSMutableSet set];
    }
}

void gannin_tts_set_callback(GanninTtsStateFn cb) {
    dispatch_async(dispatch_get_main_queue(), ^{
        g_tts_state_cb = cb;
    });
}

void gannin_tts_speak(const char *text_utf8, const char *voice_id_utf8, float rate_mult) {
    if (text_utf8 == NULL) {
        return;
    }
    NSString *text = [NSString stringWithUTF8String:text_utf8];
    if (text.length == 0) {
        return;
    }
    NSString *voiceId = (voice_id_utf8 != NULL && voice_id_utf8[0] != '\0')
        ? [NSString stringWithUTF8String:voice_id_utf8]
        : nil;

    dispatch_async(dispatch_get_main_queue(), ^{
        ensure_synth_on_main();
        AVSpeechUtterance *utt = [AVSpeechUtterance speechUtteranceWithString:text];
        float base = AVSpeechUtteranceDefaultSpeechRate;
        float rate = base * (rate_mult > 0.1f ? rate_mult : 1.0f);
        if (rate < AVSpeechUtteranceMinimumSpeechRate) rate = AVSpeechUtteranceMinimumSpeechRate;
        if (rate > AVSpeechUtteranceMaximumSpeechRate) rate = AVSpeechUtteranceMaximumSpeechRate;
        utt.rate = rate;
        // Leave `utt.voice = nil` when no explicit voice is configured so macOS
        // uses the user's real System Settings Spoken Content voice.
        if (voiceId != nil) {
            AVSpeechSynthesisVoice *voice = [AVSpeechSynthesisVoice voiceWithIdentifier:voiceId];
            if (voice != nil) {
                utt.voice = voice;
            }
        }
        [g_active_utterances addObject:utt];
        if (g_tts_state_cb != NULL) {
            g_tts_state_cb(1);
        }
        [g_synth speakUtterance:utt];
    });
}

void gannin_tts_stop(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
        [g_active_utterances removeAllObjects];
        if (g_synth != nil && g_synth.isSpeaking) {
            [g_synth stopSpeakingAtBoundary:AVSpeechBoundaryImmediate];
        }
        if (g_tts_state_cb != NULL) {
            g_tts_state_cb(0);
        }
    });
}

void gannin_tts_list_voices(GanninTtsVoiceFn cb, void *ctx) {
    if (cb == NULL) {
        return;
    }
    NSArray<AVSpeechSynthesisVoice *> *voices = [AVSpeechSynthesisVoice speechVoices];
    for (AVSpeechSynthesisVoice *v in voices) {
        int quality = 1;
        if (@available(macOS 13.0, *)) {
            if (v.quality == AVSpeechSynthesisVoiceQualityPremium) {
                quality = 3;
            } else if (v.quality == AVSpeechSynthesisVoiceQualityEnhanced) {
                quality = 2;
            }
        } else if (v.quality == AVSpeechSynthesisVoiceQualityEnhanced) {
            quality = 2;
        }
        const char *ident = v.identifier ? [v.identifier UTF8String] : "";
        const char *name = v.name ? [v.name UTF8String] : "";
        const char *lang = v.language ? [v.language UTF8String] : "";
        cb(ident, name, lang, quality, ctx);
    }
}
