import AVFoundation
import Foundation
import Speech

let outputLock = NSLock()

func emit(_ payload: [String: Any]) {
    outputLock.lock()
    defer { outputLock.unlock() }
    guard let data = try? JSONSerialization.data(withJSONObject: payload, options: []),
          let line = String(data: data, encoding: .utf8) else {
        return
    }
    FileHandle.standardOutput.write(Data((line + "\n").utf8))
}

func emitError(_ message: String) {
    emit(["event": "error", "message": message])
}

func emitFinal(_ text: String) {
    emit(["event": "final", "text": text])
}

let arguments = CommandLine.arguments
var localeIdentifier = Locale.current.identifier
if let localeIndex = arguments.firstIndex(of: "--locale"),
   localeIndex + 1 < arguments.count {
    localeIdentifier = arguments[localeIndex + 1]
}

let audioEngine = AVAudioEngine()
let recognitionRequest = SFSpeechAudioBufferRecognitionRequest()
var recognitionTask: SFSpeechRecognitionTask?
var latestText = ""
var finished = false
var stopRequested = false
var tapInstalled = false
var finalizeWorkItem: DispatchWorkItem?

func stopAudio() {
    if tapInstalled {
        audioEngine.inputNode.removeTap(onBus: 0)
        tapInstalled = false
    }
    if audioEngine.isRunning {
        audioEngine.stop()
    }
}

func finish(_ code: Int32) {
    if finished {
        return
    }
    finished = true
    finalizeWorkItem?.cancel()
    finalizeWorkItem = nil
    stopAudio()
    recognitionRequest.endAudio()
    recognitionTask?.cancel()
    recognitionTask = nil
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
        exit(code)
    }
}

func stopRecognition() {
    if finished || stopRequested {
        return
    }
    stopRequested = true
    stopAudio()
    recognitionRequest.endAudio()
    recognitionTask?.finish()
    let work = DispatchWorkItem {
        if finished {
            return
        }
        if !latestText.isEmpty {
            emitFinal(latestText)
            finish(0)
        } else {
            emitError("没有识别到语音内容")
            finish(1)
        }
    }
    finalizeWorkItem = work
    DispatchQueue.main.asyncAfter(deadline: .now() + 1.5, execute: work)
}

func startRecognition() {
    if finished || stopRequested {
        finish(0)
        return
    }
    guard let speechRecognizer = SFSpeechRecognizer(locale: Locale(identifier: localeIdentifier)) else {
        emitError("当前语言（\(localeIdentifier)）不支持语音识别")
        finish(1)
        return
    }
    recognitionRequest.shouldReportPartialResults = true
    recognitionRequest.taskHint = .dictation
    let inputNode = audioEngine.inputNode
    let format = inputNode.outputFormat(forBus: 0)
    if format.channelCount == 0 || format.sampleRate == 0 {
        emitError("未检测到可用的麦克风输入设备")
        finish(1)
        return
    }
    inputNode.removeTap(onBus: 0)
    inputNode.installTap(onBus: 0, bufferSize: 1024, format: format) { buffer, _ in
        recognitionRequest.append(buffer)
    }
    tapInstalled = true
    recognitionTask = speechRecognizer.recognitionTask(with: recognitionRequest) { result, error in
        if let result = result {
            let text = result.bestTranscription.formattedString
            if !text.isEmpty && text != latestText {
                latestText = text
                emit(["event": "partial", "text": text])
            }
            if result.isFinal {
                if !latestText.isEmpty {
                    emitFinal(latestText)
                    finish(0)
                } else {
                    emitError("没有识别到语音内容")
                    finish(1)
                }
                return
            }
        }
        if let error = error {
            if stopRequested || finished {
                return
            }
            if !latestText.isEmpty {
                emitFinal(latestText)
                finish(0)
            } else {
                emitError(error.localizedDescription)
                finish(1)
            }
        }
    }
    do {
        audioEngine.prepare()
        try audioEngine.start()
        emit(["event": "status", "state": "listening"])
    } catch {
        emitError("无法启动麦克风：\(error.localizedDescription)")
        finish(1)
    }
}

func begin() {
    emit(["event": "status", "state": "requesting-permission"])
    SFSpeechRecognizer.requestAuthorization { status in
        guard status == .authorized else {
            let message: String
            switch status {
            case .denied:
                message = "语音识别权限被拒绝，请在系统设置 → 隐私与安全性 → 语音识别中允许 DevEco Code Desktop"
            case .restricted:
                message = "系统限制了语音识别权限"
            case .notDetermined:
                message = "尚未获得语音识别权限"
            default:
                message = "无法获得语音识别权限"
            }
            emitError(message)
            finish(1)
            return
        }
        AVCaptureDevice.requestAccess(for: .audio) { granted in
            guard granted else {
                emitError("麦克风权限被拒绝，请在系统设置 → 隐私与安全性 → 麦克风中允许 DevEco Code Desktop")
                finish(1)
                return
            }
            DispatchQueue.main.async {
                startRecognition()
            }
        }
    }
}

let stdinQueue = DispatchQueue(label: "deveco.code.desktop.voice.stdin")
stdinQueue.async {
    while let line = readLine(strippingNewline: true) {
        if line == "stop" {
            DispatchQueue.main.async {
                stopRecognition()
            }
            return
        }
        if line == "cancel" {
            DispatchQueue.main.async {
                finish(0)
            }
            return
        }
    }
    DispatchQueue.main.async {
        stopRecognition()
    }
}

DispatchQueue.main.async {
    begin()
}
RunLoop.main.run()
