use std::io;
use std::net::UdpSocket;
use std::thread::sleep;
use std::time::Duration;

const E131_HEADER_ID: &[u8; 12] = b"ASC-E1.17\0\0\0";
const MAX_DRAIN_PER_PASS: usize = 128;

pub fn run_e131_server<F>(bind_addr: &str, mut apply_color: F) -> io::Result<()>
where
    F: FnMut(u8, u8, u8),
{
    let socket = UdpSocket::bind(bind_addr)?;
    socket.set_nonblocking(true)?;

    let mut buf = [0u8; 640];
    let mut last_rgb: Option<(u8, u8, u8)> = None;

    loop {
        let (len, _addr) = match socket.recv_from(&mut buf) {
            Ok(received) => received,
            // Пакетов пока нет — короткая пауза, чтобы не жечь CPU вхолостую
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                sleep(Duration::from_millis(1));
                continue;
            }
            Err(e) => return Err(e),
        };

        // Первый пакет за проход + всё, что уже успело накопиться.
        // Оставляем последний валидный цвет, остальные кадры отбрасываем.
        let mut latest_rgb = parse_e131_packet(&buf[..len]);

        for _ in 0..MAX_DRAIN_PER_PASS {
            match socket.recv_from(&mut buf) {
                Ok((len, _addr)) => {
                    if let Some(rgb) = parse_e131_packet(&buf[..len]) {
                        latest_rgb = Some(rgb);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }

        // Обновляем подсветку только если итоговый цвет реально изменился
        if let Some(rgb) = latest_rgb {
            if last_rgb != Some(rgb) {
                apply_color(rgb.0, rgb.1, rgb.2);
                last_rgb = Some(rgb);
            }
        }
    }
}

pub fn run_ddp_server<F>(bind_addr: &str, mut apply_color: F) -> io::Result<()>
where
    F: FnMut(u8, u8, u8),
{
    let socket = UdpSocket::bind(bind_addr)?;
    socket.set_nonblocking(true)?;

    let mut buf = [0u8; 2048];
    let mut last_rgb: Option<(u8, u8, u8)> = None;

    loop {
        let (len, _addr) = match socket.recv_from(&mut buf) {
            Ok(received) => received,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                sleep(Duration::from_millis(1));
                continue;
            }
            Err(e) => return Err(e),
        };

        let mut latest_rgb = parse_ddp_packet(&buf[..len]);

        for _ in 0..MAX_DRAIN_PER_PASS {
            match socket.recv_from(&mut buf) {
                Ok((len, _addr)) => {
                    if let Some(rgb) = parse_ddp_packet(&buf[..len]) {
                        latest_rgb = Some(rgb);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }

        if let Some(rgb) = latest_rgb {
            if last_rgb != Some(rgb) {
                apply_color(rgb.0, rgb.1, rgb.2);
                last_rgb = Some(rgb);
            }
        }
    }
}

fn parse_e131_packet(packet: &[u8]) -> Option<(u8, u8, u8)> {
    // 4..16   — ACN packet identifier ("ASC-E1.17\0\0\0")
    // 18..22  — вектор DMP (0x00000004)
    // 125     — start code (0x00 = данные RGB)
    // 126..129 — первый пиксель
    if packet.len() >= 129
        && &packet[4..16] == E131_HEADER_ID
        && packet[18..22] == [0, 0, 0, 4]
        && packet[125] == 0
    {
        Some((packet[126], packet[127], packet[128]))
    } else {
        None
    }
}

fn parse_ddp_packet(packet: &[u8]) -> Option<(u8, u8, u8)> {
    // Нужно минимум 10 байт заголовка + 3 байта на один RGB-пиксель
    if packet.len() < 13 {
        return None;
    }

    let flags = packet[0];
    // Если установлен флаг Query (0x02) — это запрос статуса, а не цвета
    if (flags & 0x02) != 0 {
        return None;
    }

    // Если установлен флаг Timecode (0x10), заголовок 14 байт вместо 10
    let header_len = if (flags & 0x10) != 0 { 14 } else { 10 };

    // Проверяем, что после заголовка точно есть 3 байта (R, G, B)
    if packet.len() < header_len + 3 {
        return None;
    }

    // Проверяем offset (байты 4..8): берем цвет, только если пакет начинается с 0-го пикселя
    let offset = u32::from_be_bytes([packet[4], packet[5], packet[6], packet[7]]);
    if offset != 0 {
        return None;
    }

    // Возвращаем первый пиксель сразу после заголовка
    Some((
        packet[header_len],
        packet[header_len + 1],
        packet[header_len + 2],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Собирает минимальный валидный пакет E1.31 с заданным цветом.
    fn e131_packet(r: u8, g: u8, b: u8) -> [u8; 129] {
        let mut packet = [0u8; 129];
        packet[4..16].copy_from_slice(E131_HEADER_ID);
        packet[18..22].copy_from_slice(&[0, 0, 0, 4]);
        packet[125] = 0;
        packet[126] = r;
        packet[127] = g;
        packet[128] = b;
        packet
    }

    #[test]
    fn parses_valid_e131_packet() {
        let packet = e131_packet(10, 20, 30);
        assert_eq!(parse_e131_packet(&packet), Some((10, 20, 30)));
    }

    #[test]
    fn rejects_short_packet() {
        let packet = e131_packet(10, 20, 30);
        assert_eq!(parse_e131_packet(&packet[..128]), None);
    }

    #[test]
    fn rejects_wrong_header() {
        let mut packet = e131_packet(10, 20, 30);
        packet[4] = 0;
        assert_eq!(parse_e131_packet(&packet), None);
    }

    #[test]
    fn rejects_non_zero_start_code() {
        let mut packet = e131_packet(10, 20, 30);
        packet[125] = 1;
        assert_eq!(parse_e131_packet(&packet), None);
    }

    // Собирает минимальный валидный пакет DDP (10 байт заголовок + 3 байта RGB)
    fn ddp_packet(r: u8, g: u8, b: u8) -> [u8; 13] {
        let mut packet = [0u8; 13];
        packet[0] = 0x41; // Версия 1 (0x40) + флаг Push (0x01)
        packet[2] = 0x01; // Тип данных: RGB
        packet[3] = 1; // ID устройства: 1
                       // Байты 4..8 оставляем нулями (offset = 0)
        packet[9] = 3; // Длина данных = 3 байта (1 пиксель)
        packet[10] = r;
        packet[11] = g;
        packet[12] = b;
        packet
    }

    #[test]
    fn test_parse_ddp_valid() {
        let pkt = ddp_packet(255, 128, 64);
        // Проверяем, что парсер достал именно (255, 128, 64)
        assert_eq!(parse_ddp_packet(&pkt), Some((255, 128, 64)));
    }

    #[test]
    fn test_parse_ddp_ignores_query() {
        let mut pkt = ddp_packet(255, 0, 0);
        pkt[0] |= 0x02; // Ставим флаг Query (запрос статуса)
                        // Проверяем, что парсер проигнорировал служебный пакет
        assert_eq!(parse_ddp_packet(&pkt), None);
    }

    #[test]
    fn test_parse_ddp_too_short() {
        let short_pkt = [0u8; 12]; // Не хватает 1 байта до полного пикселя
        assert_eq!(parse_ddp_packet(&short_pkt), None);
    }
}
