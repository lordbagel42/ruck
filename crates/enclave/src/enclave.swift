// The Secure Enclave for `lib.rs`. A key is a sealed text that only this Mac can use. Each function
// gives how many bytes it wrote, or -1.

import CryptoKit
import Foundation

private func write(_ bytes: Data, _ out: UnsafeMutablePointer<UInt8>, _ size: Int) -> Int {
  guard bytes.count <= size else { return -1 }
  bytes.copyBytes(to: out, count: bytes.count)
  return bytes.count
}

private func open(_ key: UnsafePointer<UInt8>, _ size: Int) -> SecureEnclave.P256.Signing.PrivateKey? {
  try? .init(dataRepresentation: Data(bytes: key, count: size))
}

@_cdecl("taut_enclave_make")
public func make(_ out: UnsafeMutablePointer<UInt8>, _ size: Int) -> Int {
  guard SecureEnclave.isAvailable, let key = try? SecureEnclave.P256.Signing.PrivateKey() else {
    return -1
  }
  return write(key.dataRepresentation, out, size)
}

@_cdecl("taut_enclave_public")
public func publicKey(
  _ key: UnsafePointer<UInt8>, _ length: Int, _ out: UnsafeMutablePointer<UInt8>, _ size: Int
) -> Int {
  guard let key = open(key, length) else { return -1 }
  return write(key.publicKey.x963Representation, out, size)
}

@_cdecl("taut_enclave_sign")
public func sign(
  _ key: UnsafePointer<UInt8>, _ length: Int, _ text: UnsafePointer<UInt8>, _ count: Int,
  _ out: UnsafeMutablePointer<UInt8>, _ size: Int
) -> Int {
  guard let key = open(key, length),
    let signed = try? key.signature(for: Data(bytes: text, count: count))
  else { return -1 }
  return write(signed.rawRepresentation, out, size)
}
